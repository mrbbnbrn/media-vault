// Folder covers that play (video and GIF covers, with "Preview: play everything
// on screen"). Only those on screen play, and at most a dozen at once: every
// playing cover is a decoder. The first ones there keep their turn; when one
// scrolls away, the next one that waits gets it.

import { useEffect, useState, useSyncExternalStore } from 'react';
import { onPreviewsPaused, previewsPaused } from './previewgate';

/** Previews rest (previewgate.ts): for what isn't a player and can't be paused, a GIF. */
export const usePreviewsPaused = () => useSyncExternalStore(onPreviewsPaused, previewsPaused);

export class PlaySlots {
  /** On screen and wanting to play, in the order they came. */
  private queue: number[] = [];
  private subs = new Map<number, Set<() => void>>();

  constructor(public readonly limit: number) {}

  plays(id: number): boolean {
    const at = this.queue.indexOf(id);
    return at >= 0 && at < this.limit;
  }

  want(id: number) {
    if (this.queue.includes(id)) return;
    this.queue.push(id);
    if (this.queue.length <= this.limit) this.tell(id);
  }

  leave(id: number) {
    const at = this.queue.indexOf(id);
    if (at < 0) return;
    this.queue.splice(at, 1);
    if (at >= this.limit) return;
    this.tell(id);
    const next = this.queue[this.limit - 1];
    if (next !== undefined) this.tell(next);
  }

  private tell(id: number) {
    this.subs.get(id)?.forEach((f) => f());
  }

  subscribe(id: number, f: () => void): () => void {
    let s = this.subs.get(id);
    if (!s) this.subs.set(id, (s = new Set()));
    s.add(f);
    return () => {
      s.delete(f);
      if (!s.size) this.subs.delete(id);
    };
  }
}

const slots = new PlaySlots(12);

// Of those, the ones that have no preview clip yet play the video itself: at most four (previewplan.ts MAX_ORIGINALS).
const originals = new PlaySlots(4);
let cards = 0;
/** May this card play the video itself now? (`on`: it has to, there is no clip.) */
export function useOriginalPlace(on: boolean): boolean {
  const [me] = useState(() => ++cards);
  useEffect(() => {
    if (!on) return;
    originals.want(me);
    return () => originals.leave(me);
  }, [on, me]);
  return useSyncExternalStore((f) => originals.subscribe(me, f), () => on && originals.plays(me));
}

// One watcher for all cards: which of them are on screen.
const watched = new Map<Element, number>();
let watcher: IntersectionObserver | null = null;
function watch(el: Element, id: number): () => void {
  watcher ??= new IntersectionObserver((list) => {
    for (const e of list) {
      const at = watched.get(e.target);
      if (at === undefined) continue;
      if (e.isIntersecting) slots.want(at);
      else slots.leave(at);
    }
  });
  watched.set(el, id);
  watcher.observe(el);
  return () => {
    watcher?.unobserve(el);
    watched.delete(el);
    slots.leave(id);
  };
}

/** May this card's cover play now? (`on`: it would like to.) */
export function usePlaySlot(id: number, on: boolean, box: React.RefObject<Element | null>): boolean {
  useEffect(() => (on && box.current ? watch(box.current, id) : undefined), [id, on, box]);
  return useSyncExternalStore((f) => slots.subscribe(id, f), () => on && slots.plays(id));
}
