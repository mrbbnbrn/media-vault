// Clean full screen: the window covers the whole monitor, no title bar.
// The viewer, multi-screen, the river and the museum share it. A viewer opened
// over a river or museum that is in full screen stays in it, and gives it back.

import { useCallback, useEffect, useSyncExternalStore } from 'react';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { inTauri } from './api';

let full = false;
const subs = new Set<() => void>();

/** The window is in clean full screen now. */
export const isCleanFullscreen = () => full;

export async function setCleanFullscreen(on: boolean): Promise<void> {
  if (full !== on) {
    full = on;
    subs.forEach((f) => f());
  }
  document.body.classList.toggle('clean-fs', on);
  try {
    if (inTauri) {
      await getCurrentWindow().setFullscreen(on);
    } else if (on && !document.fullscreenElement) {
      await document.documentElement.requestFullscreen();
    } else if (!on && document.fullscreenElement) {
      await document.exitFullscreen();
    }
  } catch {
    // Not fatal: the UI still hides itself.
  }
}

/** For the river and the museum: whether the window is in full screen, and how to switch it. It ends with them. */
export function useCleanFullscreen(): [boolean, () => void] {
  const on = useSyncExternalStore((f) => {
    subs.add(f);
    return () => subs.delete(f);
  }, isCleanFullscreen);
  useEffect(() => () => {
    if (full) void setCleanFullscreen(false);
  }, []);
  return [on, useCallback(() => void setCleanFullscreen(!full), [])];
}
