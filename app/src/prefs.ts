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
 * Saves go one after another, so an older answer can't undo a newer change.
 */
export function saveAppConfig(change: (c: AppConfig) => AppConfig): Promise<AppConfig | null> {
  if (!config) return Promise.resolve(null);
  const next = change(config);
  setPrefsConfig(next); // feels instant; the saved copy follows
  edits += 1;
  unsaved += 1;
  const p = saving.then(() => api.saveConfig(currentConfig() ?? next)).finally(() => {
    unsaved -= 1;
  });
  saving = p.catch(() => {});
  return p.then((saved) => saved);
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

let soundTimer: ReturnType<typeof setTimeout> | null = null;
/** Remember a mute / volume change for every player (volume drags are saved once they settle). */
export function rememberSound(muted: boolean, volume: number) {
  const v = viewerPrefs();
  if (v.muted === muted && v.soundVolume === volume) return;
  if (config) setPrefsConfig({ ...config, viewer: { ...v, muted, soundVolume: volume } });
  if (soundTimer) clearTimeout(soundTimer);
  soundTimer = setTimeout(() => saveViewerPrefs({ muted, soundVolume: volume }), 600);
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
