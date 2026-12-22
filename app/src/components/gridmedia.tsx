// What the Breathing grid, Pulse grid and Parallax layers show in each piece:
// a playing video (only a few at once, always muted), a video's still, a GIF
// or a picture (the small thumbnail where the piece is small).

import { useEffect, useLayoutEffect, useRef, useState, type SyntheticEvent } from 'react';
import type { PlayItem } from '../media';
import { emptyWhenGone } from '../videopool';

/** At most this many videos play at once in these modes. */
export const GRID_MAX_VIDEOS = 8;

/** The window is hidden (minimised or another app in front, on another desktop…). */
export function useHidden(): boolean {
  const [hidden, setHidden] = useState(() => typeof document !== 'undefined' && document.hidden);
  useEffect(() => {
    const on = () => setHidden(document.hidden);
    document.addEventListener('visibilitychange', on);
    return () => document.removeEventListener('visibilitychange', on);
  }, []);
  return hidden;
}

/** The mouse counts as pointing at a piece for this long after it last moved. */
const POINTED_MS = 3000;
/**
 * The piece of a wall the mouse is pointing at: it isn't swapped, you may be about to mark or open it. Only just
 * after the mouse moved over the wall: one that merely rests there would keep its piece for ever.
 */
export class Pointed {
  private piece: number | null = null;
  private spot = '';
  private at = -Infinity;
  over(piece: number | null) {
    this.piece = piece;
  }
  /** (A piece gliding along under a mouse that rests isn't a move.) */
  moved(e: { clientX: number; clientY: number }, now = performance.now()) {
    const spot = `${e.clientX},${e.clientY}`;
    if (spot === this.spot) return;
    this.spot = spot;
    this.at = now;
  }
  now(now = performance.now()): number | null {
    return now - this.at < POINTED_MS ? this.piece : null;
  }
}
export const usePointed = () => useState(() => new Pointed())[0];

/** Pause or play the playing videos inside `root` when `stopped` changes (or the pieces do). */
export function usePauseVideos(root: { current: HTMLElement | null }, stopped: boolean, deps: unknown) {
  useEffect(() => {
    root.current?.querySelectorAll<HTMLVideoElement>('video[data-play]').forEach((v) => (stopped ? v.pause() : v.play().catch(() => {})));
  }, [stopped, deps]); // eslint-disable-line react-hooks/exhaustive-deps
}

/** After this many files that couldn't be shown, no more are tried (the drive is probably gone). */
const MOST_BAD = 200;

/**
 * Files a wall couldn't show (unreadable, or a kind this PC can't play): `swap(key)` gives their
 * piece another one, and they aren't picked again: pick from `usable()`. `bad(item)`: for its onError.
 */
export function useBad(items: PlayItem[], swap: (key: string) => void) {
  const state = useRef({ items, bad: new Set<string>(), left: items });
  if (state.current.items !== items) state.current = { items, bad: new Set(), left: items };
  const swapNow = useRef(swap);
  swapNow.current = swap;
  const [api] = useState(() => ({
    usable: () => state.current.left,
    bad: (item: PlayItem) => (e: SyntheticEvent) => {
      const s = state.current;
      // (One that is being taken away says nothing about its file.)
      if (!e.currentTarget.isConnected || s.bad.has(item.key) || s.bad.size >= MOST_BAD) return;
      s.bad.add(item.key);
      s.left = s.items.filter((x) => !s.bad.has(x.key));
      setTimeout(() => state.current === s && swapNow.current(item.key), 250);
    },
  }));
  return api;
}

/**
 * A GIF on a wall. While the wall stands still it shows a still of it instead: made then, at the
 * size it is shown at, and gone again when the wall goes on (playing, it is a plain picture).
 */
export function WallGif({ src, stopped, onLoad, onError }: { src: string; stopped: boolean; onLoad?: (e: SyntheticEvent<HTMLImageElement>) => void; onError?: (e: SyntheticEvent) => void }) {
  const img = useRef<HTMLImageElement>(null);
  const still = useRef<HTMLCanvasElement>(null);
  useLayoutEffect(() => {
    const i = img.current;
    if (!i || !stopped) return;
    const draw = () => {
      const c = still.current;
      const ctx = c?.getContext('2d');
      if (!c || !ctx || !i.naturalWidth || !i.naturalHeight) return;
      const k = Math.min(1, Math.max(i.clientWidth / i.naturalWidth, i.clientHeight / i.naturalHeight) * (window.devicePixelRatio || 1));
      c.width = Math.max(1, Math.round(i.naturalWidth * k));
      c.height = Math.max(1, Math.round(i.naturalHeight * k));
      ctx.drawImage(i, 0, 0, c.width, c.height);
      c.style.objectFit = getComputedStyle(i).objectFit;
      i.style.visibility = 'hidden';
    };
    if (i.complete) draw();
    else i.addEventListener('load', draw);
    return () => {
      i.removeEventListener('load', draw);
      i.style.visibility = '';
    };
  }, [stopped, src]);
  return (
    <>
      <img ref={img} src={src} alt="" draggable={false} onLoad={onLoad} onError={onError} />
      {stopped && <canvas ref={still} aria-hidden="true" style={{ position: 'absolute', inset: 0, width: '100%', height: '100%', pointerEvents: 'none' }} />}
    </>
  );
}

export function aspectOf(i: PlayItem): number {
  if (i.width && i.height && i.width > 0 && i.height > 0) return i.width / i.height;
  return i.kind === 'video' ? 16 / 9 : 4 / 3;
}

export function GridMedia({ item, play, stopped, big, onError }: { item: PlayItem; play: boolean; stopped: boolean; big: boolean; onError?: (e: SyntheticEvent) => void }) {
  if (item.kind === 'video') {
    if (play)
      return (
        <video ref={emptyWhenGone} onError={onError} data-play src={item.src} muted loop autoPlay={!stopped} playsInline preload="auto"
          onLoadedMetadata={(e) => {
            const v = e.currentTarget;
            if (Number.isFinite(v.duration) && v.duration > 6) v.currentTime = Math.random() * (v.duration - 5);
          }} />
      );
    if (item.thumb) return <img src={item.thumb} alt="" draggable={false} onError={onError} />;
    // No thumbnail (files on this PC): the video's own first frame.
    return <video ref={emptyWhenGone} onError={onError} src={item.src} muted playsInline preload="metadata" />;
  }
  if (item.kind === 'image' && !big && item.thumb) return <img src={item.thumb} alt="" draggable={false} onError={onError} />;
  if (item.kind === 'gif') return <WallGif src={item.src} stopped={stopped} onError={onError} />;
  if (item.kind === 'image') return <img src={item.src} alt="" draggable={false} onError={onError} />;
  return item.thumb ? <img src={item.thumb} alt="" draggable={false} /> : <span className="grid-name">{item.name}</span>;
}
