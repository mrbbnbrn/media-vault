// Face recognition, the window side. Faces are found by InsightFace
// buffalo_l, run natively by the app (faceid.rs), and only with the faces
// pack (tools\faces). Pictures the app reads itself (JPEG, PNG, WebP, GIF)
// are scanned by its analysis pass (analyse.rs); this loop scans the rest:
// videos (a few frames each) and pictures only the window can decode. They
// are decoded here in memory (nothing decrypted is written anywhere) and the
// pixels are sent to the app.

import { useSyncExternalStore } from 'react';
import { api, mediaUrl, onLocked, type FaceEngineStatus, type FaceIn, type FaceScan, type FaceScanDone, type Kind, type ScanRequest } from '../api';
import { beginJob, endJob, jobList, updateJob } from '../jobs';
import { backgroundPaused, giveWay, onBackgroundPause, setBackgroundPaused } from '../bgpace';
import { onFoldersChanged } from '../folderbus';
import { saveAppConfig } from '../prefs';
import { say } from '../messages';
import { packText } from '../packs';
import { askedFor, askedText, doneText, scanRow, stoppedText } from './scanprogress';

/** Where to get the faces pack (shown when it isn't installed). */
export const NO_FACE_PACK =
  'Face recognition needs the faces download: on the Releases page, open the newest “faces-…” release, get MediaVault-faces-windows.zip and pick it in Settings → About → Install an update (or unzip it next to the app).';

/** Why faces can't be looked for, in one or two sentences (null = they can): get the download, or what went wrong. */
export function engineProblem(native: { available: boolean; problem: string | null } | null | undefined): string | null {
  if (!native || native.available) return null;
  return packText(native.problem, NO_FACE_PACK);
}

/** Pictures are sent to the native model at most this big (it finds faces at 640, and lines them up from these pixels). */
const NATIVE_SIDE = 1600;
let available = false;
let nativeDevice: string | null = null;
let nativeFailures = 0;
/** The model failed again and again: it is tried again after a while (the card or its driver may be back). */
const REST_AFTER_FAILURES = 300_000;
let restUntil = 0;

/** "native-gpu" or "native-cpu" once the faces pack is there, else "". */
export const faceBackend = () => (available ? (nativeDevice === 'gpu' ? 'native-gpu' : 'native-cpu') : '');

/** Ask the app whether the faces pack is there. */
export async function checkFaceEngine(): Promise<FaceEngineStatus | null> {
  try {
    const e = await api.facesEngine();
    available = e.native.available && Date.now() >= restUntil;
    nativeDevice = e.native.device;
    return e;
  } catch {
    return null;
  }
}

/** "Try again": the model is asked straight away, not after its rest. */
export async function tryFacesAgain(): Promise<void> {
  restUntil = 0;
  nativeFailures = 0;
  await checkFaceEngine();
  kickFaceScanner();
  await refreshFaceScan();
}

async function detect(src: CanvasImageSource, w: number, h: number, frameMs = 0): Promise<FaceIn[]> {
  const s = Math.min(1, NATIVE_SIDE / Math.max(w, h));
  const c = document.createElement('canvas');
  c.width = Math.max(1, Math.round(w * s));
  c.height = Math.max(1, Math.round(h * s));
  const g = c.getContext('2d', { willReadFrequently: true })!;
  g.imageSmoothingQuality = 'high';
  g.drawImage(src, 0, 0, c.width, c.height);
  const px = g.getImageData(0, 0, c.width, c.height).data;
  try {
    const faces = await api.facesDetect({ width: c.width, height: c.height, frameMs }, new Uint8Array(px.buffer, px.byteOffset, px.byteLength));
    nativeFailures = 0;
    return faces;
  } catch (e) {
    // The model itself failing again and again: the scan rests a few minutes (its items stay queued).
    if (++nativeFailures >= 3) {
      available = false;
      nativeFailures = 0;
      restUntil = Date.now() + REST_AFTER_FAILURES;
    }
    throw e;
  } finally {
    c.width = c.height = 0;
  }
}

function cosine(a: number[], b: number[]) {
  let s = 0;
  for (let i = 0; i < a.length; i++) s += a[i] * b[i];
  return s;
}

const timeout = <T,>(p: Promise<T>, ms: number) =>
  Promise.race([p, new Promise<T>((_, rej) => setTimeout(() => rej(new Error('timeout')), ms))]);

async function scanImage(id: number): Promise<FaceIn[]> {
  const img = new Image();
  img.crossOrigin = 'anonymous';
  img.src = mediaUrl(id);
  try {
    await timeout(img.decode(), 30_000);
    return await detect(img, img.naturalWidth, img.naturalHeight);
  } finally {
    img.src = '';
  }
}

/** A few frames spread through the video; the same person seen again is kept once. */
async function scanVideo(id: number): Promise<FaceIn[]> {
  const v = document.createElement('video');
  v.crossOrigin = 'anonymous';
  v.muted = true;
  v.preload = 'auto';
  try {
    v.src = mediaUrl(id);
    await timeout(
      new Promise<void>((res, rej) => {
        v.onloadeddata = () => res();
        v.onerror = () => rej(new Error('unsupported'));
      }),
      30_000,
    );
    const dur = Number.isFinite(v.duration) ? v.duration : 0;
    const spots = dur < 4 ? [dur / 2] : [0.1, 0.3, 0.5, 0.7, 0.9].map((p) => p * dur);
    const kept: FaceIn[] = [];
    for (const t of spots) {
      if (Math.abs(v.currentTime - t) > 0.05) {
        await timeout(
          new Promise<void>((res) => {
            v.onseeked = () => res();
            v.currentTime = t;
          }),
          15_000,
        );
      }
      if (!v.videoWidth) continue;
      for (const face of await detect(v, v.videoWidth, v.videoHeight, Math.round(t * 1000))) {
        const same = kept.findIndex((k) => cosine(k.descriptor, face.descriptor) > 0.5);
        if (same < 0) kept.push(face);
        else if (face.score * face.w > kept[same].score * kept[same].w) kept[same] = face;
      }
    }
    return kept;
  } finally {
    v.removeAttribute('src');
    v.load();
  }
}

/** Faces in one item (needs the faces pack). */
export function scanItem(id: number, kind: Kind): Promise<FaceIn[]> {
  return kind === 'video' ? scanVideo(id) : scanImage(id);
}

// ---- background scanner ------------------------------------------------------------------

let stopFn: (() => void) | null = null;
let wake: (() => void) | null = null;
/** Sleeps that can be ended. A wake that comes while the loop isn't asleep (it is just asking what to do) ends its next sleep at once. */
function naps() {
  let woken = false;
  let end: (() => void) | null = null;
  return {
    wake: () => {
      if (end) end();
      else woken = true;
    },
    sleep: (ms: number) =>
      new Promise<void>((r) => {
        const t = setTimeout(() => end?.(), woken ? 0 : ms);
        woken = false;
        end = () => {
          clearTimeout(t);
          end = null;
          r();
        };
      }),
  };
}
/** With nothing for this loop to do: how soon it looks again while the app's own pass goes on (that may
 *  leave a picture it can't read to this loop at any moment), and when nothing waits at all. */
const LOOK_AGAIN = 5000;
const LOOK_AGAIN_IDLE = 60_000;
let paused = false;
/** New pictures only while nobody is at the computer (Settings → Background). */
let awayOnly = false;
const listeners = new Set<() => void>();
const pauseListeners = new Set<(p: boolean) => void>();

export function onFaceProgress(cb: () => void): () => void {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

/** Faces were stored (also by the app's own analysis pass): pages showing them refresh. */
export function noteFaceProgress() {
  listeners.forEach((l) => l());
}

export function kickFaceScanner() {
  wake?.();
  api.analyseKick().catch(() => {});
}

/** "Stop": the queue empties (faces found stay), the scanners rest. Says so; returns how many left the queue. */
export async function stopFaceSearch(): Promise<number> {
  let n: number;
  try {
    n = await api.facesStop();
  } catch (e) {
    say(`The face scan couldn't be stopped: ${e instanceof Error ? e.message : String(e)}`, 'problem');
    return 0;
  }
  // Not paused: the next "Scan for faces" runs straight away.
  if (paused) rememberPause(false);
  paused = false;
  pauseListeners.forEach((l) => l(false));
  listeners.forEach((l) => l());
  endScanJob(stoppedText(n));
  say(stoppedText(n), 'done');
  void refreshFaceScan();
  return n;
}

/** Pause is remembered in the settings (it stays paused after a restart). */
function rememberPause(p: boolean) {
  void saveAppConfig((c) => ({ ...c, facesPaused: p })).catch(() => {});
}

export function setFaceScanPaused(p: boolean) {
  if (paused !== p) rememberPause(p);
  paused = p;
  pauseListeners.forEach((l) => l(p));
  if (!p) kickFaceScanner();
}

/** The settings arrived or changed (App): the face scan follows the remembered Pause and "only when I'm away". Nothing is saved. */
export function followFaceScanPause(p: boolean, away = awayOnly) {
  if (paused === p && awayOnly === away) return;
  paused = p;
  awayOnly = away;
  pauseListeners.forEach((l) => l(p));
  if (!p) kickFaceScanner();
}

/** When new pictures are scanned. What you ask for is always scanned at once. */
export type ScanWhen = 'always' | 'away' | 'paused';
export const faceScanWhen = (): ScanWhen => (paused ? 'paused' : awayOnly ? 'away' : 'always');
export function setFaceScanWhen(w: ScanWhen) {
  if (faceScanWhen() === w) return;
  paused = w === 'paused';
  if (!paused) awayOnly = w === 'away';
  const [p, a] = [paused, awayOnly];
  void saveAppConfig((c) => ({ ...c, facesPaused: p, facesAway: a })).catch(() => {});
  pauseListeners.forEach((l) => l(p));
  if (!p) kickFaceScanner();
}
export function useFaceScanWhen(): ScanWhen {
  return useSyncExternalStore((f) => onFaceScanPaused(f), faceScanWhen);
}
export const faceScanAway = () => awayOnly;

/** The native analysis pass follows the pause too. */
export function onFaceScanPaused(cb: (p: boolean) => void): () => void {
  pauseListeners.add(cb);
  return () => void pauseListeners.delete(cb);
}

export function faceScanPaused() {
  return paused;
}

// ---- "Scan for faces" ------------------------------------------------------------------------

/** Folder names for the progress line (the backend only knows their numbers). */
const folderNames = new Map<number, string>();
export const scanFolderName = (id: number) => folderNames.get(id);
onFoldersChanged((list) => {
  folderNames.clear();
  for (const f of list) folderNames.set(f.id, f.name);
});

/**
 * The one way to ask for a scan (folder menu, a selection, People, the Sort
 * window, the viewer): puts the items first in line, ends a pause that would
 * keep them waiting, starts the scanners and says what happens (`what`:
 * "“Holiday”", "12 items"; `quiet`: the caller says it). Returns how many wait now.
 */
export async function askFaceScan(request: ScanRequest, what = '', quiet = false): Promise<number> {
  const queued = await api.facesQueue(request);
  let wasPaused = false;
  if (queued) {
    wasPaused = paused || backgroundPaused();
    if (paused) setFaceScanPaused(false);
    if (backgroundPaused()) setBackgroundPaused(false);
  }
  kickFaceScanner();
  void refreshFaceScan();
  if (!quiet) {
    const engine = await checkFaceEngine();
    const problem = engineProblem(engine?.native);
    if (problem) say(`Faces can't be looked for yet. ${problem}`, 'problem');
    else {
      const someOff = !queued && (await api.facesOffFolders().catch(() => [])).length > 0;
      say(askedText(queued, what, wasPaused, someOff), queued ? 'note' : 'done');
    }
  }
  return queued;
}

// ---- how far it is: one line for the ring, People and the Sort window -------------------------------

let scan: FaceScan | null = null;
const scanSubs = new Set<() => void>();
/** The scan as last heard of (null: nothing known yet). */
export const faceScan = () => scan;
export function useFaceScan(): FaceScan | null {
  return useSyncExternalStore(
    (f) => {
      scanSubs.add(f);
      return () => void scanSubs.delete(f);
    },
    () => scan,
  );
}

/** News about the scan (native.ts hears it from the app). */
export function noteFaceScan(s: FaceScan | null | undefined) {
  scan = s ?? null;
  scanSubs.forEach((f) => f());
  drawScanJob();
}

/** Ask the app how far the scan is (after a button: the next message may be a while off). */
export async function refreshFaceScan(): Promise<void> {
  try {
    noteFaceScan((await api.analyseStatus()).scan);
  } catch {
    // Locked: forgotten below.
  }
}

const doneSubs = new Set<(d: FaceScanDone) => void>();
/** A scan (or the part you asked for) was finished. */
export function onFaceScanDone(cb: (d: FaceScanDone) => void): () => void {
  doneSubs.add(cb);
  return () => void doneSubs.delete(cb);
}
export function noteFaceScanDone(d: FaceScanDone) {
  endScanJob(doneText(d));
  noteFaceProgress();
  doneSubs.forEach((f) => f(d));
}

const JOB = 'faces';
let ending: ReturnType<typeof setTimeout> | null = null;

/** The scan's row in the ring: there while anything waits to be scanned. */
function drawScanJob() {
  const s = scan;
  if (!s || s.waiting <= 0) {
    // ("faces-scan-done" says what was found; without it the row just goes.)
    if (!ending && jobList().some((j) => j.id === JOB && !j.endedAt)) ending = setTimeout(() => endScanJob(), 5000);
    return;
  }
  if (ending) clearTimeout(ending);
  ending = null;
  const row = scanRow(s, scanFolderName);
  const resume = s.hold === 'paused' ? () => setFaceScanPaused(false)
    : s.hold === 'pausedAll' ? () => setBackgroundPaused(false)
      : s.hold === 'away' ? () => setFaceScanWhen('always') : null;
  const p = {
    label: row.label, detail: [row.detail, row.slow].filter(Boolean).join(' · '), done: row.done, total: row.total, left: row.secondsLeft, held: row.held,
    act: s.problem ? undefined
      : resume ? { label: s.hold === 'away' ? 'Scan now, also while you work' : 'Carry on', icon: 'play' as const, run: resume }
        : { label: 'Pause', icon: 'pause' as const, run: () => setFaceScanPaused(true) },
  };
  if (jobList().some((j) => j.id === JOB && !j.endedAt)) updateJob(JOB, p);
  else beginJob({ id: JOB, unit: 'items', long: true, quiet: row.total < 25, cancel: () => void stopFaceSearch(), cancelLabel: 'Stop', ...p });
}

/** The scan ended (`summary`: counts only, it may show as a notification). */
export function endScanJob(summary?: string) {
  if (ending) clearTimeout(ending);
  ending = null;
  endJob(JOB, { summary: summary ?? 'Face scan finished' });
}

onBackgroundPause(() => {
  if (scan) setTimeout(() => void refreshFaceScan(), 400);
});
void onLocked(() => {
  scan = null;
  folderNames.clear();
  if (ending) clearTimeout(ending);
  ending = null;
  scanSubs.forEach((f) => f());
}).catch(() => {});

// ---- the window's own loop ------------------------------------------------------------------------

/** Scans what is queued for the window, one item at a time, with little rests so the app stays smooth. */
export function startFaceScanner(): () => void {
  if (stopFn) return stopFn;
  let stopped = false;
  const { sleep, wake: wakeThis } = naps();
  wake = wakeThis;
  let upgraded = false;
  let worked = false;
  (async () => {
    let told = 0;
    const tell = (force = false) => {
      if (force || Date.now() - told > 800) {
        told = Date.now();
        listeners.forEach((l) => l());
      }
    };
    while (!stopped) {
      if (paused) {
        await sleep(60_000);
        continue;
      }
      let tasks: { id: number; kind: Kind }[];
      try {
        const engine = await checkFaceEngine();
        if (stopped) break;
        if (!available) {
          // No faces pack (People says where to get it), or the model rests after failing.
          await sleep(30_000);
          continue;
        }
        // The faces pack just arrived: everything found by the old built-in model is scanned again, once.
        if (engine && !upgraded) {
          upgraded = true;
          await api.facesUpgrade().catch(() => 0);
        }
        tasks = await api.facesNeeded(8);
      } catch {
        // The library couldn't be read just now (locking stops this loop): look again soon.
        await sleep(10_000);
        continue;
      }
      if (!tasks.length) {
        if (worked) {
          // The app's own pass names who is sure and says the scan is done.
          worked = false;
          tell(true);
          api.analyseKick().catch(() => {});
        }
        await sleep((scan?.waiting ?? 0) > 0 ? LOOK_AGAIN : LOOK_AGAIN_IDLE);
        continue;
      }
      for (const t of tasks) {
        await giveWay(() => stopped || paused, scan != null && askedFor(scan));
        if (stopped || paused || !available) break;
        try {
          const faces = await scanItem(t.id, t.kind);
          if (stopped) break;
          await api.facesSave(t.id, faces);
        } catch {
          if (stopped) break;
          // The model itself stopped working: leave the item queued.
          if (!available) break;
          await api.facesFailed(t.id).catch(() => {});
        }
        worked = true;
        tell();
        await new Promise((r) => setTimeout(r, 20));
      }
    }
  })();
  const stop = () => {
    stopped = true;
    wakeThis();
    if (stopFn === stop) stopFn = null;
  };
  stopFn = stop;
  return stop;
}
