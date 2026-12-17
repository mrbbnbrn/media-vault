// Which items the viewer over the river or the museum showed, and whose file it
// replaced (a saved rotation, or its undo), for a second look when it closes
// (overviewer.ts lookAgain).

import { useEffect, useMemo } from 'react';
import { onItemsChanged, type PlayItem } from '../media';

/** `open`: the viewer is open. */
export function useSeen(open: boolean) {
  const s = useMemo(() => {
    let ids = new Set<number>();
    let turned = new Set<number>();
    let now: number | null = null;
    return {
      note: (it: PlayItem) => {
        now = it.itemId ?? null;
        if (now == null) return;
        // (The last ones seen stay at the end.)
        ids.delete(now);
        ids.add(now);
      },
      replaced: () => {
        if (now != null) turned.add(now);
      },
      /** What was seen since the last time, and a fresh start. */
      take: () => {
        const r = { ids, turned };
        ids = new Set();
        turned = new Set();
        now = null;
        return r;
      },
    };
  }, []);
  useEffect(() => {
    if (!open) return;
    return onItemsChanged((replaced) => {
      if (replaced) s.replaced();
    });
  }, [open, s]);
  return s;
}
