// Prepared 3D for videos and GIFs (docs/video-3d-plan.md): every frame's 3D
// worked out once, in the background, when asked (the viewer's 3D menu, a
// video's or folder's right-click menu), then saved in the vault so the video
// plays with 3D smoothly, frame by frame (track3d.ts, Depth3D.tsx).
//
// What is made, and with which models, is ticked in the Prepare 3D window
// (Prepare3D.tsx) for those videos; each video keeps its choices with its 3D
// and plays with only those (the pictures' 3D switches never apply to it).
// Preparing a video again replaces what it had. For each frame: depth (any
// model), the subject outline (Lift-off, 3D only on the subject), sharper depth
// edges, and Layered 3D's background fill. The worker
// (video3dworker.ts) calms it over time and encodes it, while the graphics card
// is already on the next frames; each finished piece is saved at once, so a
// stopped job carries on where it stopped next time. What a video had before
// goes only once its new 3D is whole.
//
// Videos are decoded by the backend's ffmpeg (video3d.rs), GIFs here.
// One video at a time; the others wait in the queue. It steps aside while you
// use the window, waits while something that moves is being watched (quietwork.ts)
// and with "Pause background work", and stops on lock. What
// was asked for is kept in the vault until it is done or stopped (asked3d.ts),
// so it goes on after the next unlock.

import { useSyncExternalStore } from 'react';
import { api, mediaUrl, onLocked, vaultSession, type DepthMap, type DerivedKind, type SubjectMask } from './api';
import { backgroundPaused, giveWay, unseen, watching } from './bgpace';
import { WAITS, whenUnwatched } from './quietwork';
import { Conveyor } from './conveyor';
import { saveViewerPrefs, viewerPrefs } from './prefs';
import { beginJob, endJob, updateJob } from './jobs';
import { depthChoice, depthTag, edgesSetting, lastSpeed, pivotOf, setupOf, type DepthSetup } from './depth';
import { lastSubjectSpeed, maskStats, subjectChoice, subjectDepth, subjectSetupOf, subjectTag, type SubjectSetup } from './subject';
import { bgDepthNear, edgesStrength } from './layers';
import { inpaintChoice, inpaintPack } from './inpaint';
import { driveFull, savedChanged } from './derived';
import { allPrepared, cleanChoices, END_SLACK, findTrack, needsOutline, packIndex, parseIndex, trackChanged, trackTag, type TrackIndex, type Video3dChoices } from './track3d';
import { say } from './messages';
import { askedVideo, forgetVideos, gotOn, videoOver } from './asked3d';
import { alignTo, COLS, fillStillGood, ROWS, roundInfo, smoothInfo, tileSize, type FrameInfo } from './video3dmath';
import { knownMs, noteMs } from './speeds3d';
import { errText } from './text';

// ---- settings -------------------------------------------------------------------------------------

export { VIDEO3D_SIZES, cleanChoices } from './trackformat';

/** What the Prepare 3D window was last set to (it opens with these for a video without 3D). */
export function lastChoices(p = viewerPrefs()): Video3dChoices {
  return cleanChoices({
    depthModel: p.video3dDepthModel, lift: p.video3dLift, liftAmount: p.video3dLiftAmount, subjectOnly: p.video3dSubjectOnly,
    edges: p.video3dEdges, edgesAmount: p.video3dEdgesAmount, layered: p.video3dLayered, fillModel: p.video3dFillModel,
    fillEvery: p.video3dFillEvery, subjectModel: p.video3dSubjectModel, size: p.video3dSize, every: p.video3dEvery, calm: p.video3dCalm,
  });
}

/** Remembered for the next time the window opens. */
export function rememberChoices(c: Video3dChoices) {
  void saveViewerPrefs({
    video3dDepthModel: c.depthModel, video3dLift: c.lift, video3dLiftAmount: c.liftAmount, video3dSubjectOnly: c.subjectOnly,
    video3dEdges: c.edges, video3dEdgesAmount: c.edgesAmount, video3dLayered: c.layered, video3dFillModel: c.fillModel,
    video3dFillEvery: c.fillEvery, video3dSubjectModel: c.subjectModel, video3dSize: c.size, video3dEvery: c.every, video3dCalm: c.calm,
  });
}

/** What preparing makes from the window's choices and the installed packs, and the tag it's saved under. */
export interface Setup {
  depth: DepthSetup;
  /** A video model: this many frames go in together (null: one picture model). */
  clip: number | null;
  subject: SubjectSetup | null;
  /** Layered 3D's fill made too. */
  plate: boolean;
  /** The fill model ('' = Simple) and its square size, and on which frames it runs (every 1st–3rd). */
  fill: string;
  fillSide: number;
  fillEvery: number;
  edges: number;
  size: number;
  every: number;
  tag: string;
  /** Ticked, but its model isn't there (said in the window). */
  missing: string[];
}

/**
 * The setup for these choices (null: no depth model there). Models left '' are the ones the pictures use;
 * the outline is made only when a ticked effect needs it, the fill only for Layered 3D.
 */
export async function setupFor(c: Video3dChoices): Promise<Setup | null> {
  const p = viewerPrefs();
  const pic = depthChoice(p);
  const di = await api.depthInfo(c.depthModel || pic.model, pic.detail).catch(() => null);
  const depth = setupOf(di, edgesSetting(p.depthEdges));
  if (!depth) return null;
  const clip = di?.frames && di.frames > 1 ? di.frames : null;
  const missing: string[] = [];
  let subject: SubjectSetup | null = null;
  if (needsOutline(c)) {
    subject = subjectSetupOf(await api.subjectInfo(c.subjectModel || subjectChoice(p)).catch(() => null));
    if (!subject) missing.push('no outline model is installed, so Lift-off, 3D only on the subject, sharper edges and Layered 3D are left out');
  }
  const plate = !!subject && c.layered;
  let fill = '';
  let fillSide = 0;
  if (plate) {
    const want = c.fillModel === 'simple' ? '' : c.fillModel || inpaintChoice(p);
    if (want) {
      const info = await inpaintPack(want);
      if (info?.available) {
        fill = info.model ?? want;
        fillSide = info.inputSide && info.inputSide > 0 ? info.inputSide : 512;
      } else missing.push(`the fill model “${want}” isn't installed, so Simple fills in`);
    }
  }
  const fillEvery = plate ? c.fillEvery : 1;
  const edges = subject && c.edges ? edgesStrength(c.edgesAmount) : 0;
  const tag = trackTag({ depth: depthTag(depth), subject: subject ? subjectTag(subject) : '', edges, fill, size: c.size, every: c.every, plate, fillEvery });
  return { depth, clip, subject, plate, fill, fillSide, fillEvery, edges, size: c.size, every: c.every, tag, missing };
}

// ---- estimates ------------------------------------------------------------------------------------

export interface Want3d {
  id: number;
  kind: 'video' | 'gif';
  name: string;
  width?: number | null;
  height?: number | null;
  durationMs?: number | null;
}

/** The names the real times are kept under (speeds3d.ts): a model at its size, one run; a whole frame with this setup. */
const speedOf = {
  depth: (d: DepthSetup) => `depth:${d.model}@${d.side}`,
  outline: (s: SubjectSetup) => `outline:${s.model}@${s.side}`,
  fill: (model: string, side: number) => `fill:${model}@${side}`,
  /** The processor's part of a frame (calming, layers, packing, encoding). */
  work: (s: Pick<Setup, 'plate' | 'subject' | 'size'>) => `work:${s.plate ? 'plate' : s.subject ? 'outline' : 'depth'}@${s.size}`,
  frame: (tag: string) => `frame:${tag}`,
};

/**
 * How long one frame takes with this setup (ms), and whether that was measured here: the whole thing when a
 * video was prepared like this before, else added up from its models (each one's real time when it has run,
 * the speed test's, or a guess). The card and the processor work at the same time, so the slower one counts.
 */
export function frameMs(s: Setup): { ms: number; measured: boolean } {
  const whole = knownMs(speedOf.frame(s.tag));
  if (whole != null) return { ms: whole, measured: true };
  let measured = true;
  const real = (known: number | null, guess: number) => {
    if (known == null) measured = false;
    return known ?? guess;
  };
  const card = real(knownMs(speedOf.depth(s.depth)) ?? lastSpeed(s.depth.model, s.depth.detail)?.ms ?? null, /large|base/.test(s.depth.model) ? 450 : 120)
    + (s.subject ? real(knownMs(speedOf.outline(s.subject)) ?? lastSubjectSpeed(s.subject.model)?.ms ?? null, /lite/.test(s.subject.model) ? 600 : 2000) : 0)
    + (s.plate && s.fill ? real(knownMs(speedOf.fill(s.fill, s.fillSide)), s.fill === 'lama' ? 300 : 100) / s.fillEvery : 0);
  // Measured at 1024 px on an ordinary PC: about 0.4 s with the fill, half of that without it.
  const work = real(knownMs(speedOf.work(s)), (s.size / 1024) ** 2 * (s.plate ? 450 : s.subject ? 250 : 80));
  return { ms: Math.max(card, work) + 30, measured };
}

/** About how many frames an item has to be prepared (its real frame rate isn't known yet). */
function framesOf(it: Want3d, every: number): { frames: number; fps: number; secs: number } {
  const fps = it.kind === 'gif' ? 15 : 30;
  const secs = Math.max(1, (it.durationMs ?? 10_000) / 1000);
  return { frames: Math.ceil((secs * fps) / every), fps, secs };
}

/** Rough time (seconds) and size (bytes) to prepare these, from how long it really takes here when that's known. */
export function estimate3d(items: Want3d[], s: Setup): { seconds: number; bytes: number; frames: number; measured: boolean } {
  const { ms, measured } = frameMs(s);
  let frames = 0;
  let bytes = 0;
  for (const it of items) {
    const n = framesOf(it, s.every);
    frames += n.frames;
    const t = tileSize(it.width || 1920, it.height || 1080, s.size);
    // The encoder's budget (video3dworker.ts): an upper end; still scenes come out smaller.
    bytes += (t.w * COLS * t.h * ROWS * n.fps * 0.09 * n.secs) / 8 / s.every;
  }
  return { seconds: (frames * ms) / 1000, bytes, frames, measured };
}

/** "about 4 minutes", "about 2 hours". */
export function aboutTime(seconds: number): string {
  if (seconds < 90) return `about ${Math.max(1, Math.round(seconds / 10)) * 10} seconds`;
  if (seconds < 90 * 60) return `about ${Math.round(seconds / 60)} minutes`;
  const h = seconds / 3600;
  return `about ${h < 10 ? h.toFixed(1) : Math.round(h)} hours`;
}

// ---- the queue and its state ------------------------------------------------------------------

export interface Prep3dState {
  running: boolean;
  /** Stop was pressed: it ends after what the models are working on right now. */
  stopping: boolean;
  /** Something that moves is being watched: it goes on after that. */
  waiting: boolean;
  /** The one being prepared now (fraction 0–1; `left`: seconds still to go, from how fast it really goes, null = not known yet). */
  current: { id: number; name: string; fraction: number; left: number | null } | null;
  queue: { id: number; name: string }[];
  /** Why the last one that failed failed ('' = none since the app started), shown in the Prepare 3D window. */
  lastError?: string;
}

let state: Prep3dState = { running: false, stopping: false, waiting: false, current: null, queue: [], lastError: '' };
const subs = new Set<() => void>();
function set(patch: Partial<Prep3dState>) {
  state = { ...state, ...patch };
  subs.forEach((f) => f());
}

export function prep3dState(): Prep3dState {
  return state;
}

export function usePrep3d(): Prep3dState {
  return useSyncExternalStore(
    (cb) => {
      subs.add(cb);
      return () => subs.delete(cb);
    },
    () => state,
  );
}

/** How far this item is (0–1 while preparing, 0 while waiting; null: not in the queue). */
export function prep3dOf(s: Prep3dState, id: number): number | null {
  if (s.current?.id === id) return s.current.fraction;
  return s.queue.some((q) => q.id === id) ? 0 : null;
}

const JOB = 'video3d';
let stopAll = false;
let stopOne: number | null = null;
/** The vault locked: nothing can be saved any more, so nothing is finished either. */
let locked = false;
/** The choices of the one being prepared now, and the tag it is saved under (null: not known yet). */
let currentChoices: Video3dChoices | null = null;
let currentTag: string | null = null;
let queue: { it: Want3d; c: Video3dChoices }[] = [];
let done = 0;
let failed = 0;
let lastError = '';

const queued = () => queue.map((q) => ({ id: q.it.id, name: q.it.name }));

/**
 * Prepare these videos and GIFs with these choices (added to the queue; one already waiting takes the new
 * choices). What a video had before is replaced once the new one is whole; when only how it plays changed,
 * that's saved at once. Asked for while the last job is still stopping, they start right after it.
 */
export function prepare3d(items: Want3d[], c: Video3dChoices) {
  for (const it of items) {
    askedVideo(it.id, c);
    const known = queue.find((q) => q.it.id === it.id);
    if (known) known.c = c;
    // The one being prepared now: again only when it's being stopped, or when it was asked for differently.
    else if (state.current?.id !== it.id || stopAll || stopOne === it.id || JSON.stringify(currentChoices) !== JSON.stringify(c)) queue.push({ it, c });
  }
  set({ queue: queued() });
  if (!state.running) void run();
}

/** Stop everything (the one being prepared keeps what it made so far), and don't go on with it later. */
export function stopPrepare3d() {
  forgetVideos();
  halt();
}

function halt() {
  stopAll = true;
  queue = [];
  set({ queue: [], stopping: state.running });
  if (state.running) updateJob(JOB, { detail: 'Stopping…' });
}

/** Stop one item (taken out of the queue, or stopped if it's being prepared). */
export function stopPrepare3dOf(id: number) {
  videoOver(id);
  queue = queue.filter((q) => q.it.id !== id);
  if (state.current?.id === id) stopOne = id;
  set({ queue: queued(), stopping: stopAll || stopOne != null });
}

/** Once this is so (looked at whenever the state changes). */
function when(so: () => boolean): Promise<void> {
  return new Promise((r) => {
    const look = () => {
      if (!so()) return;
      subs.delete(look);
      r();
    };
    subs.add(look);
    look();
  });
}

/**
 * Before all prepared 3D is deleted: stops everything, and returns once nothing more of it is saved (what the
 * models are at right now is finished first; its last piece would come after the deletion, with a list naming the
 * deleted ones).
 */
export async function endPrepare3d(): Promise<void> {
  stopPrepare3d();
  await when(() => !state.running);
}

/** The same before these items' 3D under these tags is deleted: only when one of them is being prepared now. Returns its name (null: none was). */
export async function endPrepare3dOf(ids: number[], tags: string[]): Promise<string | null> {
  const now = state.current;
  if (!now || !ids.includes(now.id) || (currentTag != null && !tags.includes(currentTag))) return null;
  stopPrepare3dOf(now.id);
  await when(() => state.current?.id !== now.id);
  return now.name;
}

void onLocked(() => {
  locked = true;
  halt();
}).catch(() => {});

/** It needn't be gone on with later, unless it was asked for again meanwhile. */
function over(id: number) {
  gotOn();
  if (!queue.some((q) => q.it.id === id)) videoOver(id);
}

async function run() {
  stopAll = false;
  locked = false;
  done = 0;
  failed = 0;
  lastError = '';
  /** The vault's drive is full: it ends, and goes on after the next unlock. */
  let full = false;
  const session = vaultSession();
  set({ running: true, stopping: false });
  /** Frames done and to do, over everything in the queue (for the ring: its time left follows from it). */
  let doneFrames = 0;
  beginJob({ id: JOB, label: 'Preparing 3D for videos', long: true, unit: 'videos', total: queue.length, cancel: stopPrepare3d, cancelLabel: 'Stop' });
  try {
    while (queue.length && !stopAll) {
      const { it, c } = queue.shift()!;
      stopOne = null;
      currentChoices = c;
      currentTag = null;
      set({ current: { id: it.id, name: it.name, fraction: 0, left: null }, queue: queued(), stopping: false });
      updateJob(JOB, { total: done + failed + 1 + queue.length, detail: it.name });
      const stopped = () => stopAll || stopOne === it.id;
      const mine = framesOf(it, c.every).frames;
      try {
        const setup = await setupFor(c);
        if (!setup) throw new Error("3D needs a depth pack (Settings → AI & 3D).");
        currentTag = setup.tag;
        const whole = await prepareOne(it, setup, c, session, (f, left) => {
          set({ current: { id: it.id, name: it.name, fraction: f, left } });
          if (stopped() || state.waiting) return;
          const all = doneFrames + mine + queue.reduce((n, q) => n + framesOf(q.it, q.c.every).frames, 0);
          const fraction = (doneFrames + f * mine) / Math.max(1, all);
          // (The ring works out its own time left once it has gone on for a bit.)
          updateJob(JOB, { fraction, detail: fraction < 0.025 && left != null ? `${it.name} · ${aboutTime(left)} left` : it.name });
        }, stopped);
        // Replaces what it had: its 3D made with other choices goes now that the new one is whole
        // (stopped or failed before that, the old one keeps playing).
        if (whole) await forgetOthers(it.id, setup.tag, session).catch((e) => console.warn("The video's older 3D couldn't be deleted:", e));
        if (whole) {
          done++;
          over(it.id);
        }
      } catch (e) {
        // (Stopped, or the vault locked under it: that isn't a failure.)
        if (!stopped()) {
          failed++;
          full = driveFull(errText(e));
          lastError = full ? "the vault's drive is full" : `${it.name}: ${errText(e)}`;
          set({ lastError });
          if (full) {
            // (Everything after it would fail the same way. What was asked for stays in the vault's list.)
            halt();
            say("Preparing 3D for videos stopped: the vault's drive is full. What's done is kept. Free up some space there; the rest goes on after the next unlock.", 'problem');
          } else over(it.id); // (tried again only when asked for)
          console.warn('Preparing 3D failed:', lastError);
        }
      }
      doneFrames += mine;
      updateJob(JOB, { done: done + failed });
    }
  } finally {
    const stopped = stopAll && !full;
    currentChoices = null;
    currentTag = null;
    set({ running: false, stopping: false, waiting: false, current: null });
    endJob(JOB, {
      failed: failed > 0 && done === 0,
      summary: stopped ? `3D preparing stopped (${done} done; what was made is kept)` : failed ? `3D prepared for ${done}, failed for ${failed} (${lastError})` : `3D prepared for ${done} ${done === 1 ? 'video' : 'videos'}`,
    });
    // Asked for while the last job was stopping (Stop and lock empty the queue themselves).
    if (queue.length) void run();
  }
}

// ---- one item ---------------------------------------------------------------------------------------

export interface Frame {
  t: number;
  rgba: Uint8ClampedArray;
}

export interface Source {
  w: number;
  h: number;
  fps: number;
  duration: number;
  next(): Promise<Frame | null>;
  close(): void;
}

/** A video's size and length as the player sees it (after its rotation). */
function probeVideo(src: string): Promise<{ w: number; h: number; duration: number }> {
  return new Promise((ok, fail) => {
    const v = document.createElement('video');
    v.preload = 'metadata';
    v.muted = true;
    const done = () => {
      v.removeAttribute('src');
      v.load();
    };
    const t = setTimeout(() => {
      done();
      fail(new Error("the video didn't open"));
    }, 20_000);
    v.onloadedmetadata = () => {
      clearTimeout(t);
      const r = { w: v.videoWidth, h: v.videoHeight, duration: Number.isFinite(v.duration) ? v.duration : 0 };
      done();
      if (!r.w || !r.h) fail(new Error('the video has no picture'));
      else ok(r);
    };
    v.onerror = () => {
      clearTimeout(t);
      done();
      fail(new Error("the video couldn't be read"));
    };
    v.src = src;
  });
}

async function videoSource(id: number, size: number, start: number): Promise<Source> {
  const meta = await probeVideo(mediaUrl(id));
  const { w, h } = tileSize(meta.w, meta.h, size);
  return frameReader({
    open: (from) => api.video3dOpen(id, w, h, from),
    read: (rid) => api.video3dRead(rid, 8),
    close: (rid) => api.video3dClose(rid),
  }, w, h, start, meta.duration);
}

/** How the frames of a video come from the app (video3d.rs), as `frameReader` uses them. */
export interface FrameIo {
  open(from: number): Promise<{ id: number }>;
  read(id: number): Promise<Uint8Array>;
  close(id: number): Promise<unknown>;
}

/** A video's frames, `w` × `h`, from `start` seconds on (exported for its tests). */
export async function frameReader(io: FrameIo, w: number, h: number, start: number, duration: number): Promise<Source> {
  let open = await io.open(start);
  let buf: Frame[] = [];
  let ended = false;
  let fps = 30;
  let lastT = NaN;
  const seen: number[] = [];
  /** Decoders opened again in a row without a frame coming (a reader that keeps failing is given up). */
  let retries = 0;
  /** After opening again: frames up to the last one already handed out are skipped. */
  let after = -Infinity;
  /** The last frame when the video seemed to end too early (looked once more after it). */
  let endedAt = -Infinity;
  return {
    w,
    h,
    get fps() {
      return fps;
    },
    duration,
    async next() {
      while (!buf.length && !ended) {
        let b: Uint8Array;
        try {
          b = await io.read(open.id);
        } catch (e) {
          // The reader was stopped (a long block of frames left it unasked for too long, or ffmpeg
          // ended early): opened again just after the last frame, and carried on from there.
          if (retries++ >= 3 || !Number.isFinite(lastT)) throw e;
          void io.close(open.id).catch(() => {});
          open = await io.open(lastT + 0.0005);
          after = lastT;
          continue;
        }
        const dv = new DataView(b.buffer, b.byteOffset, b.byteLength);
        const n = dv.getUint32(0, true);
        ended = b[4] === 1;
        const px = w * h * 4;
        for (let i = 0; i < n; i++) {
          let t = dv.getFloat64(8 + i * 8, true);
          if (!Number.isFinite(t)) t = Number.isFinite(lastT) ? lastT + 1 / fps : start;
          if (t <= after) continue;
          retries = 0;
          if (seen.length < 12) {
            seen.push(t);
            if (seen.length >= 3) fps = Math.min(240, Math.max(1, (seen.length - 1) / Math.max(1e-3, seen[seen.length - 1] - seen[0])));
          }
          lastT = t;
          const o = 8 + n * 8 + i * px;
          buf.push({ t, rgba: new Uint8ClampedArray(b.buffer.slice(b.byteOffset + o, b.byteOffset + o + px)) });
        }
        // An end well before the video's length: ffmpeg may have been cut off. Opened again after the last
        // frame; it really is the end when nothing more comes.
        if (ended && lastT > endedAt && lastT < duration - END_SLACK) {
          void io.close(open.id).catch(() => {});
          open = await io.open(lastT + 0.0005);
          after = endedAt = lastT;
          ended = false;
        }
      }
      return buf.shift() ?? null;
    },
    close() {
      buf = [];
      void io.close(open.id).catch(() => {});
    },
  };
}

interface FrameDecoder {
  tracks: { ready: Promise<void>; selectedTrack?: { frameCount: number } | null };
  completed: Promise<void>;
  decode: (o: { frameIndex: number }) => Promise<{ image: VideoFrame }>;
  close: () => void;
}

function animationType(b: Uint8Array): string {
  if (b[0] === 0x89 && b[1] === 0x50) return 'image/png';
  if (b[0] === 0x52 && b[1] === 0x49 && b[8] === 0x57) return 'image/webp';
  return 'image/gif';
}

async function gifSource(src: string, size: number, from: number): Promise<Source> {
  const Dec = (globalThis as unknown as { ImageDecoder?: new (o: { data: Uint8Array; type: string }) => FrameDecoder }).ImageDecoder;
  if (!Dec) throw new Error("GIFs can't be decoded here");
  const r = await fetch(src);
  if (!r.ok) throw new Error("the GIF couldn't be read");
  const bytes = new Uint8Array(await r.arrayBuffer());
  const dec = new Dec({ data: bytes, type: animationType(bytes) });
  await dec.tracks.ready;
  await dec.completed.catch(() => {});
  const count = Math.max(1, dec.tracks.selectedTrack?.frameCount ?? 1);
  const first = await dec.decode({ frameIndex: 0 });
  const { w, h } = tileSize(first.image.displayWidth, first.image.displayHeight, size);
  first.image.close();
  const c = new OffscreenCanvas(w, h);
  const ctx = c.getContext('2d', { willReadFrequently: true });
  if (!ctx) throw new Error('no canvas');
  let i = from;
  return {
    w,
    h,
    fps: 15,
    duration: count,
    async next() {
      if (i >= count) return null;
      const f = await dec.decode({ frameIndex: i });
      try {
        ctx.clearRect(0, 0, w, h);
        ctx.drawImage(f.image, 0, 0, w, h);
      } finally {
        f.image.close();
      }
      const t = i++;
      return { t, rgba: ctx.getImageData(0, 0, w, h).data };
    },
    close() {
      dec.close();
    },
  };
}

/** A worker, with replies matched to requests. */
function asking(w: Worker) {
  let n = 0;
  const waiting = new Map<number, { ok: (v: Record<string, unknown>) => void; fail: (e: Error) => void }>();
  w.onmessage = (e: MessageEvent<Record<string, unknown> & { id: number; error?: string }>) => {
    const j = waiting.get(e.data.id);
    waiting.delete(e.data.id);
    if (!j) return;
    if (e.data.error) j.fail(new Error(e.data.error));
    else j.ok(e.data);
  };
  w.onerror = (e) => {
    for (const j of waiting.values()) j.fail(new Error(e.message || 'the worker stopped'));
    waiting.clear();
  };
  return {
    ask<T>(msg: Record<string, unknown>, transfer: Transferable[] = []): Promise<T> {
      const id = ++n;
      return new Promise<T>((ok, fail) => {
        waiting.set(id, { ok: ok as (v: Record<string, unknown>) => void, fail });
        w.postMessage({ ...msg, id }, transfer);
      });
    },
    close: () => w.terminate(),
  };
}

/** Square copies of frames for a model, made in a worker of their own. The frames are lent to it meanwhile. */
function squareMaker(w: number, h: number) {
  const worker = asking(new Worker(new URL('./squareworker.ts', import.meta.url), { type: 'module' }));
  return {
    async of(shots: { rgba: Uint8ClampedArray }[], side: number): Promise<Uint8Array[]> {
      const frames = shots.map((b) => b.rgba.buffer as ArrayBuffer);
      const r = await worker.ask<{ frames: ArrayBuffer[]; squares: ArrayBuffer[] }>({ w, h, side, frames }, frames);
      shots.forEach((b, i) => (b.rgba = new Uint8ClampedArray(r.frames[i])));
      return r.squares.map((q) => new Uint8Array(q));
    },
    close: worker.close,
  };
}

type Piece = { bytes: Uint8Array | ArrayBuffer; t0: number; t1: number; frames: number };

/** A frame on its way through the models. */
interface Shot {
  n: number;
  t: number;
  rgba: Uint8ClampedArray;
  depth?: DepthMap;
  mask?: SubjectMask | null;
}

/** What the worker says about a calmed frame. */
interface CalmedShot {
  depth: DepthMap;
  mask: SubjectMask | null;
  hole: Uint8Array | null;
  /** The frame at the fill model's size (only on the frames it may run on). */
  square: Uint8ClampedArray | null;
  luma: Float32Array;
  cut: boolean;
  moving: number;
}

/** While you use the window, preparing lets go of the graphics card between two calls, for at most this long (ms). */
const ASIDE_MS = 4000;
/** Waiting because something plays: said in the ring and the Prepare 3D window. */
function waits(on: boolean) {
  set({ waiting: on });
  const name = state.current?.name;
  if (name && !state.stopping) updateJob(JOB, { detail: on ? `${name} · ${WAITS}` : name });
}
/**
 * Steps aside for you, waits while something that moves is being watched and as long as background work is
 * paused. Returns how long it waited (ms).
 */
async function stepAside(stopped: () => boolean): Promise<number> {
  // (Nobody is looking: on with it. A hidden window's timers also only run now and then.)
  if (unseen()) return 0;
  const t0 = performance.now();
  do {
    await whenUnwatched(stopped, waits);
    const t1 = performance.now();
    await giveWay(() => stopped() || (!backgroundPaused() && performance.now() - t1 > ASIDE_MS));
  } while (!stopped() && !unseen() && watching());
  return performance.now() - t0;
}

/** Frames worked out together, one model at a time (see prepareOne). */
const BLOCK = 24;
/** The worker may have at most this many frames left to finish when the next block's are handed to it (memory). */
const BEHIND = 8;
/** Frames per depth / outline call (one turn on the graphics card each). */
const DEPTH_PER_CALL = 8;
const OUTLINE_PER_CALL = 4;
/** A video model's runs overlap by this many frames (to line them up). */
const OVERLAP = 8;

const realSource = (it: Want3d, size: number, from: number) => (it.kind === 'video' ? videoSource(it.id, size, from) : gifSource(mediaUrl(it.id), size, from));
let openSource = realSource;
/** Tests only: frames from somewhere else (null puts the real way back). */
export function setPrepSource(f: typeof realSource | null) {
  openSource = f ?? realSource;
}

/** One video or GIF. True once all of it is prepared (false: stopped part way; what was made is kept). */
async function prepareOne(it: Want3d, s: Setup, c: Video3dChoices, session: number, progress: (f: number, left: number | null) => void, stopped: () => boolean): Promise<boolean> {
  const name = (k: string) => `${s.tag}.${k}`;
  /** Into the vault this was asked for in, never into one opened after it was locked. */
  const put = async (k: string, bytes: Uint8Array) => {
    if (locked) throw new Error('The vault was locked.');
    await api.derivedPut(it.id, 'track', name(k), bytes, session);
  };
  let index = parseIndex(await api.derivedGet(it.id, 'track', name('i')));
  if (index) {
    // Pieces its list names but that aren't there (deleted while it was being prepared): on from the first of them.
    const there = new Set(await api.derivedPieces(it.id, s.tag));
    const gap = index.segs.findIndex((g) => !there.has(g.n));
    if (gap >= 0) index = { ...index, segs: index.segs.slice(0, gap), complete: false, short: undefined };
    // Made with the same setup (only how it plays may have changed): its choices are saved at once.
    index.choices = c;
    await put('i', packIndex(index));
    trackChanged(it.id);
    if (allPrepared(index)) {
      await dropLeftOver(it.id, index, session);
      progress(1, 0);
      return true;
    }
  }
  const last = index?.segs[index.segs.length - 1];
  // Carries on after the last saved piece.
  const from = last ? (it.kind === 'gif' ? last.t1 + 1 : last.t1 + 0.0005) : 0;
  // (Before the video is opened: its reader is given up when it isn't asked for frames for long.)
  if (watching()) await stepAside(stopped);
  if (stopped()) return false;
  const src = await openSource(it, s.size, from);
  const worker = asking(new Worker(new URL('./video3dworker.ts', import.meta.url), { type: 'module' }));
  const squares = squareMaker(src.w, src.h);
  try {
    const { w, h } = src;
    const init = await worker.ask<{ codec: string }>({ op: 'init', w, h, fps: src.fps, plate: s.plate, subject: !!s.subject });
    if (!index || index.w !== w || index.h !== h) {
      index = {
        v: 2, tag: s.tag, kind: it.kind, w, h, codec: init.codec, segs: [], every: s.every, complete: false,
        has: { subject: !!s.subject, plate: s.plate },
        models: { depth: depthTag(s.depth), subject: s.subject ? subjectTag(s.subject) : '', fill: s.plate ? s.fill || 'simple' : '', edges: s.edges },
        duration: src.duration, made: Date.now(), choices: c,
      };
    }
    const idx: TrackIndex = index;
    const save = async (p: Piece) => {
      const bytes = p.bytes instanceof Uint8Array ? p.bytes : new Uint8Array(p.bytes);
      const n = idx.segs.length ? idx.segs[idx.segs.length - 1].n + 1 : 0;
      await put(`s${n}`, bytes);
      idx.segs.push({ n, t0: p.t0, t1: p.t1, frames: p.frames, bytes: bytes.length });
      idx.v = 2;
      idx.made = Date.now();
      idx.codec = init.codec;
      await put('i', packIndex(idx));
      trackChanged(it.id);
      savedChanged();
      gotOn();
    };
    /** The video's frames (its real frame rate is known once a few have come). */
    const total = () => (src.duration > 0 ? (it.kind === 'gif' ? src.duration : src.duration * src.fps) : 0);
    const saveAll = async (r: { segments?: Piece[] }) => {
      for (const p of r.segments ?? []) await save(p);
    };
    /** How far the finished frames reach (frames of the video), where this run began, and one frame's time here (ms). */
    const at = (t: number) => (it.kind === 'gif' ? t + 1 : t * src.fps);
    let reached = it.kind === 'gif' ? from : from * src.fps;
    const say = () => {
      const ms = knownMs(speedOf.frame(s.tag)) ?? frameMs(s).ms;
      const all = total();
      progress(all > 0 ? Math.min(0.99, reached / all) : 0, all > 0 ? (Math.max(0, all - reached) / s.every) * (ms / 1000) : null);
    };
    say();
    // Frames being finished in the worker; their pieces are saved in order as they come, nobody waits for them.
    const finishing = new Conveyor<{ t: number; segments?: Piece[] }>(async (r) => {
      await saveAll(r);
      reached = at(r.t);
      say();
    });
    let skip = 0;
    let ended = false;
    // A video model sees its frames in runs of `clip`: each run starts with the last OVERLAP frames of the
    // one before (already done), so the new run's depth can be lined up with the old one at the seam.
    const block = s.clip ? s.clip - OVERLAP : BLOCK;
    let before: { square: Uint8Array; depth: DepthMap }[] = [];
    let k = 0;
    let lastFill: { data: Uint8Array; w: number; h: number; luma: Float32Array } | null = null;
    let info: FrameInfo | null = null;
    const fillWanted = s.plate && !!s.fill && !!s.fillSide;
    /** Time spent standing aside in this block (it isn't how fast preparing goes). */
    let aside = 0;
    /** One model over these frames, several per call; the next call's squares are made while the card is busy. */
    const overAll = async (shots: Shot[], perCall: number, side: number, speed: string, run: (sq: Uint8Array[]) => Promise<void>) => {
      const parts: Shot[][] = [];
      for (let i = 0; i < shots.length; i += perCall) parts.push(shots.slice(i, i + perCall));
      const make = (p: Shot[] | undefined) => {
        const q = p ? squares.of(p, side) : null;
        q?.catch(() => {}); // (noticed when its turn comes)
        return q;
      };
      let next = make(parts[0]);
      for (let i = 0; i < parts.length; i++) {
        const sq = (await next)!;
        next = make(parts[i + 1]);
        aside += await stepAside(stopped);
        if (stopped()) {
          await next;
          return;
        }
        const t0 = performance.now();
        await run(sq);
        noteMs(speed, (performance.now() - t0) / parts[i].length);
      }
    };
    while (!ended && !stopped()) {
      // A block of frames, then each model over the whole block in turn (several frames per call): the
      // graphics card keeps one model loaded at a time when they don't all fit, so going model by model
      // per frame reloaded them for every frame. Meanwhile the worker finishes the block before.
      const t0 = performance.now();
      aside = 0;
      if (k > 0 && watching()) aside += await stepAside(stopped);
      if (stopped()) break;
      const frames: Shot[] = [];
      while (frames.length < block) {
        const f = await src.next();
        if (!f) {
          ended = true;
          break;
        }
        // Every second frame only, when set so.
        if (s.every === 2 && skip++ % 2 === 1) continue;
        frames.push({ n: k++, t: f.t, rgba: f.rgba });
      }
      if (!frames.length) break;
      const ds = s.depth;
      const dreq = { width: ds.side, height: ds.side, model: ds.model, detail: ds.detail, soft: ds.soft ?? 1 };
      if (s.clip) {
        await overAll(frames, frames.length, ds.side, speedOf.depth(ds), async (sq) => {
          const maps = await api.depthEstimateMany(dreq, [...before.map((b) => b.square), ...sq]);
          const fresh = maps.slice(before.length);
          // Lined up with the run before where they overlap (same frames, depth from two runs).
          const lined = before.length ? alignTo(before.map((b) => b.depth), maps.slice(0, before.length), fresh) : fresh;
          frames.forEach((b, i) => (b.depth = lined[i]));
          before = frames.slice(-OVERLAP).map((b, i, all) => ({ square: sq[frames.length - all.length + i], depth: b.depth! }));
        });
      } else {
        let i = 0;
        await overAll(frames, DEPTH_PER_CALL, ds.side, speedOf.depth(ds), async (sq) => {
          for (const m of await api.depthEstimateMany(dreq, sq)) frames[i++].depth = m;
        });
      }
      const sub = s.subject;
      if (sub && !stopped()) {
        let i = 0;
        await overAll(frames, OUTLINE_PER_CALL, sub.side, speedOf.outline(sub), async (sq) => {
          for (const m of await api.subjectEstimateMany({ width: sub.side, height: sub.side, model: sub.model }, sq)) frames[i++].mask = m;
        });
      }
      if (stopped()) break;
      // All of the block's frames calmed over time, in order (a moment each, ahead of those still being
      // finished), so the fill model can then go through them without waiting for the worker.
      await finishing.room(BEHIND, stopped);
      if (stopped()) break;
      const calmed = await Promise.all(frames.map((b) => worker.ask<CalmedShot>({
        op: 'calm', n: b.n, t: b.t, rgba: b.rgba.buffer, depth: b.depth, mask: b.mask ?? null,
        holeSide: fillWanted ? s.fillSide : 0, square: !lastFill || b.n % s.fillEvery === 0,
      }, [b.rgba.buffer as ArrayBuffer])));
      // Then frame by frame, in order: its fill (one model), and off to be finished while the next one starts.
      for (let i = 0; i < frames.length; i++) {
        if (stopped()) break;
        const b = frames[i];
        const calm = calmed[i];
        const now: FrameInfo = {
          p: pivotOf(calm.depth),
          z: calm.mask ? subjectDepth(calm.depth, calm.mask) : null,
          b: calm.mask ? bgDepthNear(calm.depth, calm.mask) : null,
          st: calm.mask ? maskStats(calm.mask) : null,
          mo: calm.moving,
        };
        info = smoothInfo(info, now, calm.cut);
        let fill: { data: ArrayBuffer; w: number; h: number } | null = null;
        if (fillWanted && calm.hole && now.st) {
          // The fill model on every 1st–3rd frame (and on a new scene); the frames between reuse its fill, and
          // so do the ones after it while the picture still looks as it did then.
          const due = !lastFill || calm.cut || (b.n % s.fillEvery === 0 && !fillStillGood(calm.luma, lastFill.luma));
          if (due && calm.square) {
            aside += await stepAside(stopped);
            if (stopped()) break;
            const f0 = performance.now();
            const sq = calm.square;
            const out = await api.inpaintEstimate({ width: s.fillSide, height: s.fillSide, model: s.fill }, new Uint8Array(sq.buffer, sq.byteOffset, sq.byteLength), calm.hole);
            noteMs(speedOf.fill(s.fill, s.fillSide), performance.now() - f0);
            lastFill = { data: out.data.slice(), w: out.w, h: out.h, luma: calm.luma };
          }
          if (lastFill) fill = { data: lastFill.data.slice().buffer as ArrayBuffer, w: lastFill.w, h: lastFill.h };
        }
        finishing.add(worker.ask<{ segments?: Piece[]; ms?: number }>({ op: 'finish', n: b.n, fill, edges: s.edges, info: roundInfo(info) }, fill ? [fill.data] : []).then((r) => {
          if (r.ms) noteMs(speedOf.work(s), r.ms);
          return { t: b.t, segments: r.segments };
        }));
      }
      await finishing.room(Infinity); // (something went wrong there: said now)
      // How long a frame really takes, for the time left and the next estimate.
      if (!stopped()) noteMs(speedOf.frame(s.tag), (performance.now() - t0 - aside) / frames.length);
    }
    // (Locked: nothing can be saved any more.)
    if (locked) return false;
    // The frames still being finished (stopped: those not started yet are left out), the ones waiting for
    // the frames after them, and the last piece.
    const rest = worker.ask<{ segments?: Piece[] }>({ op: 'end', drop: stopped() });
    rest.catch(() => {});
    await finishing.drained();
    await saveAll(await rest);
    if (ended && !stopped()) {
      if (!idx.segs.length) throw new Error('no frames came out of it');
      idx.complete = true;
      if (!allPrepared(idx)) idx.short = true;
      await put('i', packIndex(idx));
      trackChanged(it.id);
      await dropLeftOver(it.id, idx, session);
      progress(1, 0);
      return true;
    }
    // (Stopped: what was made so far is kept; the next time carries on from there.)
    return false;
  } finally {
    worker.close();
    squares.close();
    src.close();
  }
}

/** Pieces a finished track doesn't name go: made again from the start, it can have fewer than before. (Not worth failing for.) */
async function dropLeftOver(id: number, i: TrackIndex, session: number) {
  try {
    const named = new Set(i.segs.map((g) => g.n));
    const extra = (await api.derivedPieces(id, i.tag)).filter((n) => !named.has(n));
    if (!extra.length) return;
    await api.derivedDropPieces(id, i.tag, extra, session);
    savedChanged();
  } catch (e) {
    console.warn("Left-over 3D pieces couldn't be deleted:", e);
  }
}

/** Delete an item's prepared 3D made with any other tag than `keep` ('' = all of it). */
export async function forgetOthers(id: number, keep: string, session: number) {
  const tags = (await api.derivedSummary([id])).filter((g) => g.kind === 'track' && g.model !== keep).map((g) => g.model);
  if (!tags.length) return;
  await api.derivedRemove([id], tags.map((t): [DerivedKind, string] => ['track', t]), session);
  trackChanged(id);
  savedChanged();
}

/**
 * For the window: of these videos, how many have prepared 3D, and which are already made with this setup
 * and finished (for those only how they play changes). Looked at for the first `max` only.
 */
export async function existing3d(items: Want3d[], tag: string, max = 60): Promise<{ looked: number; has: number; same: Set<number> }> {
  const some = items.slice(0, max);
  const same = new Set<number>();
  let has = 0;
  await Promise.all(some.map(async (it) => {
    const i = await findTrack(it.id, tag);
    if (!i) return;
    has++;
    if (i.tag === tag && allPrepared(i)) same.add(it.id);
  }));
  return { looked: some.length, has, same };
}

export { trackChanged };
export type { TrackIndex };
