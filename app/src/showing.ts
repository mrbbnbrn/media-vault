// The river or the museum is on screen: background work goes at the slow pace
// meanwhile, as while a video plays (bgpace.ts), because nobody touches the mouse
// there and the library's own work would run flat out under it. Not while the
// viewer is on top (it says so itself when a video plays) or the window is hidden.

import { useEffect } from 'react';
import { setPlaying } from './activity';
import { setShowing } from './bgpace';
import { isWindowResting, onWindowResting } from './previewgate';

export function useShowing(on: boolean) {
  useEffect(() => {
    if (!on) return;
    let told = false;
    const tell = (v: boolean) => {
      if (v === told) return;
      told = v;
      setShowing(v);
    };
    tell(!isWindowResting());
    const off = onWindowResting((resting) => tell(!resting));
    return () => {
      off();
      tell(false);
    };
  }, [on]);
}

/**
 * Something that goes on by itself is on screen (a wall, the river): it counts as playing, so the
 * vault doesn't lock while you watch it (activity.ts). Not while the window is hidden.
 */
export function useWatching(source: string, on: boolean) {
  useEffect(() => {
    if (!on) return;
    const tell = (resting: boolean) => setPlaying(source, !resting);
    tell(isWindowResting());
    const off = onWindowResting(tell);
    return () => {
      off();
      setPlaying(source, false);
    };
  }, [source, on]);
}
