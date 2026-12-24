// Decoded pictures for the viewer, in memory only.
//
//  - Decoding happens off the main thread (createImageBitmap), straight to
//    about the size it is shown at (the viewer's box, or one multi-screen
//    panel's), so a 50-megapixel photo opens without freezing the window and
//    costs ~10 MB to keep instead of ~200 MB. The decrypted file stays
//    alongside, so the full picture can be decoded (again off the main
//    thread) once you zoom in past what that copy holds, and the 3D
//    drawing and its models don't fetch and decrypt it again.
//  - A copy too small for a bigger box is decoded again. Only this cache ever
//    closes a bitmap, and never one somebody draws (holdPicture).
//  - The last few pictures stay decoded (going back and forth is instant),
//    and the viewer decodes the next ones ahead of time (preload()).
//  - Everything is let go when the last viewer closes, the vault locks, a
//    picture's file changes (saved rotation), or the window is hidden for a
//    while; and older pictures go first when the memory budget is reached.
//
// Nothing is ever written to disk: bytes live in ordinary memory and are
// only wrapped in a Blob for the moment of decoding.

import { NO_MEMORY, noRoom } from './wholepicture';
import { onLocked } from './api';
import { fitScale, type Fit } from './flip';
import { onItemsChanged } from './media';

export interface Picture {
  src: string;
  /** What to draw: a copy about as big as it is shown, or the whole picture if it is small. */
  bmp: ImageBitmap;
  /** The picture's real size (pixels, turned as the file says). */
  natural: { w: number; h: number };
  /** `bmp` is the whole picture. */
  full: boolean;
  /** The decrypted file, kept while `bmp` is a reduced copy (for zooming in). */
  bytes: Uint8Array<ArrayBuffer> | null;
}

export interface GifBytes {
  gif: true;
  bytes: Uint8Array<ArrayBuffer>;
}

type Value = Picture | GifBytes;

/** Most recently used last; older ones go first, except those held or wanted. */
export class Lru<V> {
  private map = new Map<string, { v: V; cost: number }>();
  private held = new Map<string, number>();
  private wanted = new Set<string>();
  /** Forgotten while held (drawn right now): released only when no longer drawn. */
  private retired = new Map<string, V[]>();
  total = 0;

  constructor(
    public maxEntries: number,
    public maxCost: number,
    private release: (v: V) => void,
  ) {}

  get size() {
    return this.map.size;
  }

  has(k: string) {
    return this.map.has(k);
  }

  get(k: string): V | undefined {
    const e = this.map.get(k);
    if (!e) return undefined;
    this.map.delete(k);
    this.map.set(k, e);
    return e.v;
  }

  set(k: string, v: V, cost: number) {
    const old = this.map.get(k);
    if (old) {
      this.map.delete(k);
      this.total -= old.cost;
      if (old.v !== v) this.lend(k, old.v);
    }
    this.map.set(k, { v, cost });
    this.total += cost;
    // Never the one just added: whoever decoded it is about to draw it.
    this.trim(this.maxEntries, this.maxCost, k);
  }

  /** Not (or no longer) kept: let go of it, but only once nobody draws this picture any more. */
  lend(k: string, v: V) {
    if (this.held.has(k)) this.retired.set(k, [...(this.retired.get(k) ?? []), v]);
    else this.release(v);
  }

  delete(k: string) {
    const e = this.map.get(k);
    if (!e) return;
    this.map.delete(k);
    this.total -= e.cost;
    this.release(e.v);
  }

  /** In use (drawn right now): never let go until unheld. */
  hold(k: string) {
    this.held.set(k, (this.held.get(k) ?? 0) + 1);
  }

  unhold(k: string) {
    const n = (this.held.get(k) ?? 0) - 1;
    if (n > 0) this.held.set(k, n);
    else {
      this.held.delete(k);
      // Forgotten while it was on screen: let go of it now that nothing draws it.
      const old = this.retired.get(k);
      if (old) {
        this.retired.delete(k);
        old.forEach((v) => this.release(v));
      }
    }
    this.trim();
  }

  /** About to be shown (preloaded): kept before older ones. Replaces the last set. */
  want(keys: Iterable<string>) {
    this.wanted = new Set(keys);
    this.trim();
  }

  private keep(k: string) {
    return this.held.has(k) || this.wanted.has(k);
  }

  /** Let go of the oldest until within the limits (held and wanted ones stay). */
  trim(maxEntries = this.maxEntries, maxCost = this.maxCost, spare?: string) {
    for (const k of [...this.map.keys()]) {
      if (this.map.size <= maxEntries && this.total <= maxCost) return;
      if (k !== spare && !this.keep(k)) this.delete(k);
    }
  }

  /** Let go of everything not drawn right now (and not among `spare`). */
  dropUnheld(spare: readonly string[] = []) {
    for (const k of [...this.map.keys()]) if (!this.held.has(k) && !spare.includes(k)) this.delete(k);
  }

  /** Let go of this one, unless it is drawn or about to be shown. */
  dropIdle(k: string) {
    if (!this.keep(k)) this.delete(k);
  }

  /**
   * Forget everything: the next request decodes afresh. A picture drawn right now is
   * not closed under the one drawing it (that crashed the viewer after "Save as copy"):
   * it leaves the cache and is let go once it is no longer drawn.
   */
  clear() {
    for (const k of [...this.map.keys()]) {
      const e = this.map.get(k)!;
      this.map.delete(k);
      this.total -= e.cost;
      this.lend(k, e.v);
    }
    this.wanted.clear();
  }

  keys(): string[] {
    return [...this.map.keys()];
  }
}

const MB = 1024 * 1024;

/** How much decoded pictures may take: an eighth of the computer's memory, between 256 MB and 1 GB. */
export function budgetBytes(deviceMemoryGb: number | undefined): number {
  const gb = deviceMemoryGb && deviceMemoryGb > 0 ? deviceMemoryGb : 8;
  return Math.max(256 * MB, Math.min(1024 * MB, (gb * 1024 * MB) / 8));
}

/**
 * How many decoded pictures are kept: at least the last 5 shown plus the next 2 and 1
 * behind, and more when the memory allows (a screen-sized photo is about 15 MB), so going
 * back a dozen pictures, or 4 multi-screen panels at once, don't decode again.
 */
const ENTRIES = Math.max(8, Math.min(32, Math.floor(budgetBytes(typeof navigator !== 'undefined' ? (navigator as { deviceMemory?: number }).deviceMemory : undefined) / (20 * MB))));

function costOf(v: Value): number {
  if ('gif' in v) return v.bytes.byteLength;
  return v.bmp.width * v.bmp.height * 4 + (v.bytes?.byteLength ?? 0);
}

const cache = new Lru<Value>(
  ENTRIES,
  budgetBytes(typeof navigator !== 'undefined' ? (navigator as { deviceMemory?: number }).deviceMemory : undefined),
  (v) => {
    if (!('gif' in v)) v.bmp.close();
  },
);
const inflight = new Map<string, Promise<Value>>();
let generation = 0;

/** Where a picture is shown: the box in device pixels, how it fills it, and whether it is turned on its side there. */
export interface ShownBox {
  w: number;
  h: number;
  fit: Fit;
  turned?: boolean;
}
interface Size {
  w: number;
  h: number;
}

/** A little more than is shown, so a small zoom stays sharp without the whole picture. */
const HEADROOM = 1.25;

/** How big a picture of real size `size` is drawn in `box`, against its own pixels (1 = all of them; never more). */
function shownScale(size: Size, box: ShownBox, fit: Fit = box.fit): number {
  const [w, h] = box.turned ? [size.h, size.w] : [size.w, size.h];
  return Math.min(1, fitScale(box.w, box.h, w, h, fit === 'cover' ? 'cover' : 'contain'));
}

/**
 * The size to decode to for a picture of real size `size` shown in `box`:
 * what is drawn there plus a little headroom, never more than filling the box
 * takes. Null = decode as it is.
 */
export function displayScale(size: Size | null | undefined, box: ShownBox): number | null {
  if (!size || size.w <= 0 || size.h <= 0 || box.w <= 0 || box.h <= 0) return null;
  const k = Math.min(shownScale(size, box) * HEADROOM, shownScale(size, box, 'cover'));
  // Not worth a reduced copy for pictures barely bigger than the box.
  return k >= 0.8 ? null : k;
}

/** Is this decoded copy big enough for `box`? */
export function bigEnough(p: { bmp: { width: number }; natural: Size; full: boolean }, box: ShownBox): boolean {
  return p.full || p.bmp.width >= p.natural.w * shownScale(p.natural, box) - 2;
}

/** The whole window, for a picture that isn't in a viewer yet. */
export function windowBox(): ShownBox {
  if (typeof window === 'undefined') return { w: 1920, h: 1080, fit: 'contain' };
  const dpr = window.devicePixelRatio || 1;
  return { w: Math.round(window.innerWidth * dpr), h: Math.round(window.innerHeight * dpr), fit: 'contain' };
}
/** The box the full viewer showed pictures in last: the next pictures are made ready for it, also from the grid. */
let usualBox: ShownBox | null = null;

// ---- decoding in a worker (decodeworker.ts) ---------------------------------------------

let worker: Worker | null | undefined;
let jobId = 0;
type Decoded = { bmp?: ImageBitmap; data?: ArrayBuffer; w?: number; h?: number; bytes: ArrayBuffer };
const jobs = new Map<number, { ok: (r: Decoded) => void; fail: (e: Error) => void }>();

function decoder(): Worker | null {
  if (worker !== undefined) return worker;
  try {
    worker = new Worker(new URL('./decodeworker.ts', import.meta.url), { type: 'module' });
    worker.onmessage = (e: MessageEvent<Decoded & { id: number; error?: string }>) => {
      const j = jobs.get(e.data.id);
      jobs.delete(e.data.id);
      if (!j) return e.data.bmp?.close();
      if (e.data.bmp || e.data.data) j.ok(e.data);
      else j.fail(Object.assign(new Error(e.data.error ?? 'decode failed'), { bytes: e.data.bytes }));
    };
    worker.onerror = () => {
      // No worker after all: decode here from now on.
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

/**
 * Decode `bytes` (optionally to `resizeWidth` wide) without blocking the
 * window. The bytes travel to the worker and back without being copied;
 * the returned array is the one to keep using.
 */
async function bitmapOf(bytes: Uint8Array<ArrayBuffer>, resizeWidth?: number, resizeHeight?: number): Promise<{ bmp: ImageBitmap; bytes: Uint8Array<ArrayBuffer> }> {
  const w = decoder();
  if (w) {
    const id = ++jobId;
    try {
      const r = await new Promise<Decoded>((ok, fail) => {
        jobs.set(id, { ok, fail });
        w.postMessage({ id, bytes: bytes.buffer, resizeWidth, resizeHeight }, [bytes.buffer]);
      });
      return { bmp: r.bmp!, bytes: new Uint8Array(r.bytes) };
    } catch (e) {
      const back = (e as { bytes?: ArrayBuffer }).bytes;
      if (!back) throw e;
      // Couldn't decode there: one more try here (older engines without createImageBitmap in workers).
      bytes = new Uint8Array(back);
    }
  }
  return { bmp: await bitmapHere(bytes, resizeWidth, resizeHeight), bytes };
}

/** A file up to this big is copied from memory (a moment); a bigger one is fetched again. */
const COPY_BYTES = 32 * MB;
/** A decoded picture up to this many pixels is copied to the worker (that part is done by the window's thread). */
const COPY_PIXELS = 6_000_000;

/** On its way for the screen right now: its file and its copy are there in a moment (they are decoded one after the other anyway). */
const underWay = async (src: string) => void (await inflight.get(src)?.catch(() => null));

/** The decrypted file: a copy of the one kept with the picture on screen, else fetched. */
async function bytesOf(src: string): Promise<Uint8Array<ArrayBuffer>> {
  const v = cache.get(src);
  const kept = v && !('gif' in v) ? v.bytes : null;
  return kept?.byteLength && kept.byteLength <= COPY_BYTES ? kept.slice() : fetchBytes(src);
}

/**
 * The decoded picture in memory, when `w` × `h` can be made from it as well as from the file: the whole
 * picture (the very same pixels come out), or, for a model's input (`input`), a copy at least twice as big.
 * (A copy hardly bigger than what is wanted would come out softer.)
 */
export function decodedFor(src: string, w: number, h: number, input: boolean): ImageBitmap | null {
  const v = cache.get(src);
  if (!v || 'gif' in v || !w || !h) return null;
  const { width, height } = v.bmp;
  if (!width || width * height > COPY_PIXELS) return null;
  return v.full || (input && width >= 2 * w && height >= 2 * h) ? v.bmp : null;
}

/** `bmp` resized to `w` × `h` in the worker, as a bitmap or as pixels (null: not there, or it failed). `bmp` stays as it is. */
async function fromDecoded(bmp: ImageBitmap, w: number, h: number, pixels: boolean): Promise<Decoded | null> {
  const wk = decoder();
  if (!wk) return null;
  const id = ++jobId;
  try {
    return await new Promise<Decoded>((ok, fail) => {
      jobs.set(id, { ok, fail });
      wk.postMessage({ id, bmp, resizeWidth: w, resizeHeight: h, pixels }); // (a copy travels)
    });
  } catch {
    jobs.delete(id);
    return null;
  }
}

/**
 * A picture's RGBA pixels at `w` × `h` (stretched to it), decoded, resized and read in
 * the worker: the 3D models' input, the 3D layers. Nothing of it runs on the window's
 * thread (a high-quality resize there froze the window for up to a second per photo).
 * `input`: for a model (it may be made from the copy on screen; the layers need the file's own pixels).
 */
export async function pixelsOffThread(src: string, w: number, h: number, input = false): Promise<{ data: Uint8ClampedArray; w: number; h: number } | null> {
  await underWay(src);
  const here = decodedFor(src, w, h, input);
  const made = here && (await fromDecoded(here, w, h, true));
  if (made?.data) return { data: new Uint8ClampedArray(made.data), w: made.w!, h: made.h! };
  const bytes = await bytesOf(src).catch(() => null);
  if (!bytes) return null;
  const wk = decoder();
  if (wk) {
    const id = ++jobId;
    try {
      const r = await new Promise<Decoded>((ok, fail) => {
        jobs.set(id, { ok, fail });
        wk.postMessage({ id, bytes: bytes.buffer, resizeWidth: w, resizeHeight: h, pixels: true }, [bytes.buffer]);
      });
      if (r.data) return { data: new Uint8ClampedArray(r.data), w: r.w!, h: r.h! };
    } catch {
      // Below, here.
    }
  }
  try {
    const again = bytes.buffer.byteLength ? bytes : await bytesOf(src);
    const bmp = await bitmapHere(again, w, h);
    try {
      const c = new OffscreenCanvas(bmp.width, bmp.height);
      const ctx = c.getContext('2d', { willReadFrequently: true });
      if (!ctx) return null;
      ctx.drawImage(bmp, 0, 0);
      return { data: ctx.getImageData(0, 0, bmp.width, bmp.height).data, w: bmp.width, h: bmp.height };
    } finally {
      bmp.close();
    }
  } catch {
    return null;
  }
}

/** A picture decoded and resized to `w` × `h` in the worker (for drawing it, e.g. as a 3D texture). */
export async function bitmapOffThread(src: string, w: number, h: number): Promise<ImageBitmap | null> {
  await underWay(src);
  const here = decodedFor(src, w, h, false);
  const made = here && (await fromDecoded(here, w, h, false));
  if (made?.bmp) return made.bmp;
  const bytes = await bytesOf(src).catch(() => null);
  if (!bytes) return null;
  try {
    return (await bitmapOf(bytes, w, h)).bmp;
  } catch {
    return null;
  }
}

/**
 * `bmp` sharply resized to `w` × `h`, in the worker (a high-quality resize takes a
 * while, and here it would stop the window). `bmp` itself stays as it is.
 */
export async function resizeOffThread(bmp: ImageBitmap, w: number, h: number): Promise<ImageBitmap> {
  const resizeWidth = Math.max(1, Math.round(w));
  const resizeHeight = Math.max(1, Math.round(h));
  const made = await fromDecoded(bmp, resizeWidth, resizeHeight, false);
  if (made?.bmp) return made.bmp;
  return createImageBitmap(bmp, { resizeWidth, resizeHeight, resizeQuality: 'high' });
}

async function bitmapHere(bytes: Uint8Array<ArrayBuffer>, resizeWidth?: number, resizeHeight?: number): Promise<ImageBitmap> {
  const blob = new Blob([bytes]);
  const opts: ImageBitmapOptions = { imageOrientation: 'from-image' };
  if (resizeWidth) Object.assign(opts, { resizeWidth, resizeQuality: 'high' });
  if (resizeWidth && resizeHeight) opts.resizeHeight = resizeHeight;
  try {
    return await createImageBitmap(blob, opts);
  } catch {
    // Older engines: without the extra options.
    try {
      return await createImageBitmap(blob, resizeWidth ? { resizeWidth } : undefined);
    } catch (e) {
      throw (await noRoom(blob, e)) ? new Error(NO_MEMORY) : e;
    }
  }
}

async function fetchBytes(src: string, signal?: AbortSignal): Promise<Uint8Array<ArrayBuffer>> {
  const r = await fetch(src, { signal });
  if (!r.ok) throw new Error(String(r.status));
  return new Uint8Array(await r.arrayBuffer());
}

async function decode(src: string, kind: 'image' | 'gif', size: Size | null | undefined, box: ShownBox): Promise<Value> {
  let bytes = await fetchBytes(src);
  if (kind === 'gif') return { gif: true, bytes };
  let known = size;
  let more = 1;
  // (Twice at most. The known size may be the other way round, turned by the file's orientation tag; or
  // the engine counted the width before turning it upright, and the copy came out too small.)
  for (let round = 0; round < 2; round++) {
    const k = displayScale(known, box);
    if (k == null || !known || k * more >= 1) break;
    const r = await bitmapOf(bytes, Math.max(1, Math.round(known.w * k * more)));
    bytes = r.bytes;
    const a = r.bmp.width / r.bmp.height;
    const like = (s: Size) => Math.abs(a - s.w / s.h) < 0.02 * a;
    const natural: Size | null = like(known) ? known : like({ w: known.h, h: known.w }) ? { w: known.h, h: known.w } : null;
    const p: Picture | null = natural && { src, bmp: r.bmp, natural, full: false, bytes };
    if (p && bigEnough(p, box)) return p;
    const got = r.bmp.width;
    r.bmp.close();
    if (!natural) break;
    if (natural === known) more = (natural.w * shownScale(natural, box) * 1.02) / got;
    known = natural;
  }
  // The size we were told is of no use: the whole picture, to be sure.
  const { bmp } = await bitmapOf(bytes);
  return { src, bmp, natural: { w: bmp.width, h: bmp.height }, full: true, bytes: null };
}

async function decodeRetrying(src: string, kind: 'image' | 'gif', size: Size | null | undefined, box: ShownBox) {
  try {
    return await decode(src, kind, size, box);
  } catch (e) {
    // Out of memory? Let go of everything not on screen and try once more.
    if (!cache.size) throw e;
    cache.dropUnheld();
    return await decode(src, kind, size, box);
  }
}

const fine = (v: Value, box: ShownBox) => 'gif' in v || bigEnough(v, box);

/**
 * A picture big enough for `box` (or a GIF's bytes), from memory if it is there, else fetched
 * and decoded. Hold it (holdPicture) before asking, and for as long as you draw it: the cache
 * alone closes bitmaps, and one nobody holds may go at any time.
 */
export function loadPicture(src: string, kind: 'image' | 'gif', size?: Size | null, box: ShownBox = usualBox ?? windowBox()): Promise<Value> {
  hookUp();
  const have = cache.get(src);
  if (have && fine(have, box)) return Promise.resolve(have);
  const running = inflight.get(src);
  // (Asked for by somebody with a smaller box? Then once more, bigger.)
  if (running) return running.then((v) => (fine(v, box) ? v : loadPicture(src, kind, size, box)));
  const gen = generation;
  const p = decodeRetrying(src, kind, size, box).then(
    (v) => {
      inflight.delete(src);
      // Forgotten meanwhile (locked, file changed): only for whoever waits for it right now.
      if (gen !== generation) cache.lend(src, v);
      else cache.set(src, v, costOf(v));
      return v;
    },
    (e) => {
      inflight.delete(src);
      throw e;
    },
  );
  inflight.set(src, p);
  return p;
}

/** Already decoded? (No fetch.) With `box`: and big enough for it. */
export function cachedPicture(src: string, box?: ShownBox): Value | undefined {
  const v = cache.get(src);
  return v && box && !fine(v, box) ? undefined : v;
}

/** The whole picture at full resolution (the caller owns it and closes it). */
export function fullPicture(p: Picture): Promise<ImageBitmap | null> {
  return fromBytes(p);
}

/**
 * The picture decoded afresh at exactly w × h (a sharp resample for a zoom
 * between the kept copy and full size), made in the worker from the file
 * rather than from the whole decoded picture, so the window never stalls.
 */
export function resizedPicture(p: Picture, w: number, h: number): Promise<ImageBitmap | null> {
  return fromBytes(p, Math.max(1, Math.round(w)), Math.max(1, Math.round(h)));
}

async function fromBytes(p: Picture, w?: number, h?: number): Promise<ImageBitmap | null> {
  if (p.full) return null;
  // The bytes are lent to the worker meanwhile; whoever else asks just then reads the file again.
  const lent = p.bytes;
  p.bytes = null;
  const r = await bitmapOf(lent ?? (await fetchBytes(p.src)), w, h);
  p.bytes ??= r.bytes;
  return r.bmp;
}

/** The viewer draws this one: it stays while drawn. */
export function holdPicture(src: string): () => void {
  cache.hold(src);
  return () => cache.unhold(src);
}

let preloadToken = 0;

/**
 * Decode these ahead of time, one after the other, nearest first (pictures
 * and GIFs; anything else is skipped). Replaces the previous wish list.
 * `box`: the viewer's, when it is the one asking (the grid's go for the same).
 */
export function preloadPictures(list: { src: string; kind: string; size?: Size | null }[], box?: ShownBox) {
  hookUp();
  if (box) usualBox = box;
  const at = box ?? usualBox ?? windowBox();
  const want = list.filter((x) => x.kind === 'image' || x.kind === 'gif');
  cache.want(want.map((x) => x.src));
  const token = ++preloadToken;
  (async () => {
    for (const x of want) {
      if (token !== preloadToken) return;
      await loadPicture(x.src, x.kind as 'image' | 'gif', x.size, at).catch(() => {});
    }
  })();
}

/** The pictures made ready from the grid last: only these few stay. */
const HOVERED = 4;
let hovered: string[] = [];
let hoveredAt = 0;
/** Pointed at in the grid: made ready for opening. Let go like after a viewer when none is opened. */
export function preloadHovered(x: { src: string; kind: string; size?: Size | null }) {
  hovered = [x.src, ...hovered.filter((s) => s !== x.src)];
  hoveredAt = Date.now();
  preloadPictures([x]);
  for (const s of hovered.splice(HOVERED)) cache.dropIdle(s);
  if (!users && !letGo) letGoLater();
}

// ---- videos: the next ones start loading (details and first pictures) ----------------

const warm = new Map<string, HTMLVideoElement>();

/**
 * Let the next videos load their details and first part ahead of time, in
 * hidden players that are never shown. The file's first chunks are then
 * already decrypted and kept (protocol.rs) when the real player asks.
 */
export function warmVideos(srcs: string[]) {
  if (typeof document === 'undefined') return;
  const keep = new Set(srcs.slice(0, 2));
  for (const [s, v] of warm) {
    if (keep.has(s)) continue;
    v.removeAttribute('src');
    v.load();
    warm.delete(s);
  }
  for (const s of keep) {
    if (warm.has(s)) continue;
    const v = document.createElement('video');
    v.preload = 'metadata';
    v.muted = true;
    v.crossOrigin = 'anonymous';
    v.src = s;
    warm.set(s, v);
  }
}

/** Let go of every decoded picture (and stop warming videos). */
export function forgetPictures() {
  generation += 1;
  preloadToken += 1;
  hovered = [];
  cache.clear();
  warmVideos([]);
}

let users = 0;
/** After the last viewer closes, decoded pictures stay this long (reopening the same picture is instant). */
const KEEP_AFTER_CLOSE_MS = 60_000;
let letGo: ReturnType<typeof setTimeout> | null = null;
function letGoLater() {
  if (letGo) clearTimeout(letGo);
  letGo = setTimeout(() => {
    letGo = null;
    if (users) return;
    if (Date.now() - hoveredAt >= KEEP_AFTER_CLOSE_MS) return forgetPictures();
    // Still browsing the grid: the last few pointed at stay a little longer.
    cache.dropUnheld(hovered);
    letGoLater();
  }, KEEP_AFTER_CLOSE_MS);
}
/**
 * A viewer is open (call the returned function when it closes). A minute after the last one
 * closes, everything is let go (locking lets go at once).
 */
export function viewerOpened(): () => void {
  users += 1;
  if (letGo) {
    clearTimeout(letGo);
    letGo = null;
  }
  let done = false;
  return () => {
    if (done) return;
    done = true;
    users -= 1;
    if (users <= 0) {
      users = 0;
      warmVideos([]);
      letGoLater();
    }
  };
}

let hooked = false;
function hookUp() {
  if (hooked || typeof document === 'undefined') return;
  hooked = true;
  onLocked(() => forgetPictures()).catch(() => {});
  onItemsChanged((replaced) => replaced && forgetPictures());
  // Hidden for a minute (minimised, another program in front): keep only what is on screen.
  let t: ReturnType<typeof setTimeout> | null = null;
  document.addEventListener('visibilitychange', () => {
    if (t) clearTimeout(t);
    t = document.hidden ? setTimeout(() => cache.dropUnheld(), 60_000) : null;
  });
}
