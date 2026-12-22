// App settings that deep components (the player) read and change without
// threading them through every screen. App keeps this in step with the
// saved config.

import { useSyncExternalStore } from 'react';
import { api, DEFAULT_VIEWER, type AppConfig, type ViewerSettings } from './api';

let config: AppConfig | null = null;
const subs = new Set<() => void>();

let faceInit = false;
export function setPrefsConfig(c: AppConfig) {
  // The face-box switch starts as it was left last time.
  if (!faceInit) {
    faceInit = true;
    faceBoxesNow = !!c.viewer?.faceBoxes;
    faceTick += 1;
  }
  config = c;
  subs.forEach((f) => f());
}

function subscribe(f: () => void) {
  subs.add(f);
  return () => subs.delete(f);
}

/** The settings as they are now (every change anywhere included). */
export function currentConfig(): AppConfig | null {
  return config;
}

/** The settings, drawn again when anything changes them. */
export function useAppConfig(): AppConfig | null {
  return useSyncExternalStore(subscribe, () => config);
}

let saving: Promise<unknown> = Promise.resolve();
/** Changes that follow each other this quickly (a slider, the colour picker) are written once, when they stop. */
const SETTLE_MS = 300;
let lastChange = -Infinity;
/** What the next write answers: every change made since the last one. */
let waiting: { changes: number; timer?: ReturnType<typeof setTimeout>; done: Promise<AppConfig>; settle: (p: Promise<AppConfig>) => void } | null = null;
// How often the settings were changed here, and how many of those changes are still being saved.
let edits = 0;
let unsaved = 0;
/** Before asking the app for its settings: a mark for `configIsNewest`. */
export const configMark = () => (unsaved ? -1 : edits);
/** Nothing was changed here since `mark`: the settings the app answered with are the newest. */
export const configIsNewest = (mark: number) => mark >= 0 && mark === edits;
/**
 * Change and save the settings, always starting from the latest ones (so a change in one
 * place never writes back old values of another: Settings used to keep its own copy).
 * Saves go one after another, so an older answer can't undo a newer change. A change on its own
 * is written at once; a row of them once, when it stops (or at once when you let go: flushSettings).
 */
export function saveAppConfig(change: (c: AppConfig) => AppConfig): Promise<AppConfig | null> {
  if (!config) return Promise.resolve(null);
  setPrefsConfig(change(config)); // feels instant; the saved copy follows
  edits += 1;
  unsaved += 1;
  const now = performance.now();
  const quick = now - lastChange < SETTLE_MS;
  lastChange = now;
  if (!waiting) {
    let settle!: (p: Promise<AppConfig>) => void;
    const done = new Promise<AppConfig>((r) => (settle = r));
    waiting = { changes: 0, done, settle };
  }
  const { done } = waiting;
  waiting.changes += 1;
  if (waiting.timer) clearTimeout(waiting.timer);
  if (quick) waiting.timer = setTimeout(flushSettings, SETTLE_MS);
  else flushSettings();
  return done;
}

/** Write what is waiting to be written now. */
export function flushSettings() {
  if (!waiting) return;
  const { changes, timer, settle } = waiting;
  waiting = null;
  if (timer) clearTimeout(timer);
  const p = saving.then(() => api.saveConfig(config!)).finally(() => {
    unsaved -= changes;
  });
  saving = p.catch(() => {});
  settle(p);
}
// A click, letting go of a slider, leaving the window, locking or closing it (by mouse or keys): nothing waits any longer.
if (typeof window !== 'undefined') {
  for (const e of ['pointerup', 'pointerdown', 'click', 'keyup', 'blur', 'pagehide']) window.addEventListener(e, flushSettings);
  window.addEventListener('keydown', (e) => {
    if (e.altKey || e.ctrlKey || e.metaKey) flushSettings();
  }, true);
}

/** Face boxes: remembered like every other viewer setting (read once when the settings first arrive). */
let faceBoxesNow = false;
let faceTick = 0;

export function viewerPrefs(): ViewerSettings {
  return { ...DEFAULT_VIEWER, ...(config?.viewer ?? {}), faceBoxes: faceBoxesNow };
}

let cache: { from: ViewerSettings | undefined; tick: number; value: ViewerSettings } | null = null;
function snapshot(): ViewerSettings {
  if (!cache || cache.from !== config?.viewer || cache.tick !== faceTick) cache = { from: config?.viewer, tick: faceTick, value: viewerPrefs() };
  return cache.value;
}

export function useViewerPrefs(): ViewerSettings {
  return useSyncExternalStore(subscribe, snapshot);
}

/** Sound settings every new player starts with. */
export function withSound<T extends { muted: boolean; volume: number }>(s: T): T {
  const v = viewerPrefs();
  return { ...s, muted: v.muted, volume: v.soundVolume };
}

/** Remember a mute / volume change for every player. */
export function rememberSound(muted: boolean, volume: number) {
  const v = viewerPrefs();
  if (v.muted === muted && v.soundVolume === volume) return;
  void saveViewerPrefs({ muted, soundVolume: volume });
}

/** Unmuting with the volume at 0 gives 20% so there is sound right away. */
export const UNMUTE_VOLUME = 0.2;
export function unmuteVolume(volume: number): number {
  return volume > 0 ? volume : UNMUTE_VOLUME;
}

export async function saveViewerPrefs(patch: Partial<ViewerSettings>) {
  if (!config) return;
  try {
    await saveAppConfig((c) => ({ ...c, viewer: { ...viewerPrefs(), ...patch } }));
  } catch {
    /* keep the local change; it is saved with the next settings change */
  }
}

/** Face boxes in the grid and the viewer (the library's switch sets the same choice). Remembered. */
export function useFaceBoxes(): boolean {
  return useViewerPrefs().faceBoxes;
}
export function setFaceBoxes(on: boolean) {
  if (faceBoxesNow === on) return;
  faceBoxesNow = on;
  faceTick += 1;
  subs.forEach((f) => f());
  void saveViewerPrefs({ faceBoxes: on });
}
