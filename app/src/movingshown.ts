// The viewer shows something that moves without a video: a slideshow, a GIF, a 3D picture
// whose camera goes by itself. Background work steps aside meanwhile (bgpace.ts setShowing).
// Not while the window can't be seen; and a picture left open for the night doesn't hold
// everything up for good: it no longer counts once nobody touched the window for half an
// hour, as the grid's previews (a slideshow does: showing.ts useShowing).

import { useEffect } from 'react';
import { PREVIEWS_WATCHED_MS, setShowing } from './bgpace';
import { sinceInput } from './calm';
import { isWindowResting, onWindowResting } from './previewgate';

export class MovingShown {
  private on = false;
  private told = false;
  private off: (() => void) | null = null;
  private timer: ReturnType<typeof setInterval> | null = null;

  /** It moves now, or stands still. Saying the same again costs nothing (every drawn frame may). */
  set(on: boolean) {
    if (on === this.on) return;
    this.on = on;
    if (on) {
      this.off = onWindowResting(() => this.tell());
      this.timer = setInterval(() => this.tell(), 60_000);
    } else {
      this.off?.();
      this.off = null;
      if (this.timer) clearInterval(this.timer);
      this.timer = null;
    }
    this.tell();
  }

  private tell() {
    const v = this.on && !isWindowResting() && sinceInput() < PREVIEWS_WATCHED_MS;
    if (v === this.told) return;
    this.told = v;
    setShowing(v);
  }
}

/** The same for a component: while `on`, until it goes. */
export function useMovingShown(on: boolean) {
  useEffect(() => {
    if (!on) return;
    const m = new MovingShown();
    m.set(true);
    return () => m.set(false);
  }, [on]);
}
