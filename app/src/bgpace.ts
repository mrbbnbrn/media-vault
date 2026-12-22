// Background work steps aside: the window's own background loops (thumbnails,
// preview clips, fingerprints, face scanning, 3D preparing) wait between
// items while you are using the window, go slower while a video plays (or the
// river or the museum is showing), and otherwise run when the window has a
// free moment. Work you asked for hardly waits for your hands.
// The backend's own loops are told the same (api.setUserBusy, userbusy.rs),
// each reason on its own.

import { api, inTauri } from './api';
import { onBusyChange, userBusy } from './calm';

let videoPlaying = 0;
let showing = 0;

// "Pause background work" (the jobs ring): every background loop waits, and so
// does the backend's analysis, until it is switched back on. Jobs you started
// (imports, exports…) are not affected; they have their own Stop.
let pausedAll = false;
const pauseSubs = new Set<() => void>();
export const backgroundPaused = () => pausedAll;
export function setBackgroundPaused(on: boolean) {
  if (pausedAll === on) return;
  pausedAll = on;
  pauseSubs.forEach((f) => f());
  tellBackend();
}
export function onBackgroundPause(f: () => void) {
  pauseSubs.add(f);
  return () => {
    pauseSubs.delete(f);
  };
}

/** A video is playing in the viewer (or stopped): background work slows down meanwhile. */
export function setVideoPlaying(on: boolean) {
  videoPlaying = Math.max(0, videoPlaying + (on ? 1 : -1));
  tellBackend();
}

/**
 * Something that keeps the computer busy is showing (the river, the museum), or
 * was closed: background work slows down meanwhile, as it does for a video.
 * Call it once with true when it opens and once with false when it closes.
 */
export function setShowing(on: boolean) {
  showing = Math.max(0, showing + (on ? 1 : -1));
  tellBackend();
}

/** The window can't be seen (minimised): nobody is using it, and its timers only run now and then. Work you asked for goes on without stepping aside. */
export const unseen = () => typeof document !== 'undefined' && document.hidden && !pausedAll;

const idle = (timeout: number) =>
  new Promise<void>((r) => {
    const w = globalThis as unknown as { requestIdleCallback?: (cb: () => void, o?: { timeout: number }) => number };
    if (w.requestIdleCallback) w.requestIdleCallback(() => r(), { timeout });
    else setTimeout(r, 0);
  });

/** Work you asked for waits this long for your hands to rest, at most. */
const ASKED_WAIT_MS = 1000;

/**
 * Await between two items of background work: returns once the user has paused
 * (or `stopped()`), after a breather while a video plays, in an idle moment.
 * `asked`: you asked for this work (a face scan of a folder), so it goes on
 * after a second even while you use the window.
 */
export async function giveWay(stopped: () => boolean = () => false, asked = false): Promise<void> {
  const from = Date.now();
  while (!stopped() && (pausedAll || (userBusy() && !(asked && Date.now() - from >= ASKED_WAIT_MS)))) await new Promise((r) => setTimeout(r, 250));
  if (stopped()) return;
  const heavy = videoPlaying > 0 || showing > 0;
  if (heavy) await new Promise((r) => setTimeout(r, 400));
  await idle(heavy ? 1000 : 300);
}

// ---- the backend's own loops ---------------------------------------------------------------------

/** How the window is used now, each reason on its own. */
export const using = () => ({ busy: userBusy(), video: videoPlaying > 0, paused: pausedAll, showing: showing > 0 });

let told = '';
let tellTimer: ReturnType<typeof setTimeout> | null = null;

function tellBackend() {
  if (!inTauri || tellTimer) return;
  // Busy is said at once; calm a moment later (a short pause between clicks isn't calm yet).
  const u = using();
  tellTimer = setTimeout(() => {
    tellTimer = null;
    const now = using();
    const key = JSON.stringify(now);
    if (key === told) return;
    told = key;
    api.setUserBusy(now).catch(() => {
      told = ''; // said again with the next change
    });
  }, u.busy || u.video || u.paused || u.showing ? 0 : 200);
}

/** Say it again (a vault was opened: the backend forgot it when the last one locked). */
export function tellBackendAgain() {
  told = '';
  tellBackend();
}

onBusyChange(tellBackend);
