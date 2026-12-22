// Tells the backend when the user is active, so auto-lock only happens when
// they are truly idle: no mouse/keyboard AND nothing playing. While something plays in
// front, the screen stays on too (Windows would turn it off during a picture slideshow).

import { api } from './api';
import { isWindowResting, onWindowResting } from './previewgate';

const INPUT_THROTTLE_MS = 5_000;
const PLAYING_BEAT_MS = 10_000;

let lastSent = 0;
const playingSources = new Set<string>();
let beat: ReturnType<typeof setInterval> | null = null;

/** Throttle helper, exported for tests. */
export function shouldSend(now: number, last: number, every: number): boolean {
  return now - last >= every;
}

function onInput() {
  const now = Date.now();
  if (shouldSend(now, lastSent, INPUT_THROTTLE_MS)) {
    lastSent = now;
    api.reportActivity('input').catch(() => {});
  }
}

export function startActivityTracking(): () => void {
  const events = ['mousemove', 'mousedown', 'keydown', 'wheel', 'touchstart'] as const;
  events.forEach((e) => window.addEventListener(e, onInput, { passive: true }));
  return () => events.forEach((e) => window.removeEventListener(e, onInput));
}

/** A video, a slideshow or a multi-screen panel is playing right now. */
export const anythingPlaying = () => playingSources.size > 0;

// ---- the screen stays on ----

/** The playing sources there is something to look at of (a song needs no screen). */
const watched = new Set<string>();
let screenOn: WakeLockSentinel | null = null;
let asking = false;
const wantScreen = () => watched.size > 0 && !isWindowResting();

/** Holds the screen on, or lets it go, as things are now. */
async function keepScreenOn() {
  if (!wantScreen()) {
    const l = screenOn;
    screenOn = null;
    await l?.release().catch(() => {});
    return;
  }
  if (screenOn || asking || typeof navigator === 'undefined' || !navigator.wakeLock) return;
  asking = true;
  try {
    const l = await navigator.wakeLock.request('screen');
    if (!wantScreen()) return void (await l.release());
    screenOn = l;
    // (The web engine takes it back by itself, e.g. when the window is hidden.)
    l.addEventListener('release', () => {
      if (screenOn === l) screenOn = null;
    });
  } catch {
    // Not allowed just now: asked again with the next beat.
  } finally {
    asking = false;
  }
}
onWindowResting(() => void keepScreenOn());

/**
 * Mark something as playing (a slideshow, a video, a multi-screen panel).
 * While any source is playing, the vault never locks for being idle, and the screen
 * stays on (`toWatch` false: a song, which goes on with the screen off).
 */
export function setPlaying(source: string, playing: boolean, toWatch = true): void {
  if (playing) playingSources.add(source);
  else playingSources.delete(source);
  if (playing && toWatch) watched.add(source);
  else watched.delete(source);
  void keepScreenOn();

  if (playingSources.size > 0 && !beat) {
    api.reportActivity('playing').catch(() => {});
    beat = setInterval(() => {
      api.reportActivity('playing').catch(() => {});
      void keepScreenOn();
    }, PLAYING_BEAT_MS);
  } else if (playingSources.size === 0 && beat) {
    clearInterval(beat);
    beat = null;
  }
}

export function stopAllPlaying(): void {
  playingSources.clear();
  watched.clear();
  void keepScreenOn();
  if (beat) clearInterval(beat);
  beat = null;
}
