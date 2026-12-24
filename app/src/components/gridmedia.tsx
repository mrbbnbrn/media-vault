// What the Breathing grid, Pulse grid and Parallax layers show in each piece:
// a playing video (only a few at once, always muted), a video's still, a GIF
// or a picture, each only as big as the piece needs (wallfit.ts). The Wall and
// the Mosaic use the same parts.

import { useEffect, useLayoutEffect, useRef, useState, type SyntheticEvent } from 'react';
import type { PlayItem } from '../media';
import { emptyWhenGone } from '../videopool';
import { bitmapToFit } from '../fitpicture';
import { CLIP_LONG, CLIP_STRETCH, CLIP_STRETCH_ON, coverNeed, longSide, THUMB_LONG, THUMB_STRETCH, tooSoft, Turns, type Shown } from '../wallfit';
import './grids.css';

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

/** The inner size of a wall (CSS px), 0 × 0 until it is measured. */
export function useInner(root: { current: HTMLElement | null }): Shown {
  const [size, setSize] = useState<Shown>({ w: 0, h: 0 });
  useLayoutEffect(() => {
    const el = root.current;
    if (!el) return;
    const read = () => setSize((s) => (s.w === el.clientWidth && s.h === el.clientHeight ? s : { w: el.clientWidth, h: el.clientHeight }));
    const ro = new ResizeObserver(read);
    ro.observe(el);
    read();
    return () => ro.disconnect();
  }, [root]);
  return size;
}

/** The space between the pieces of a grid (grids.css, .wall). */
export const GRID_GAP = 3;
/** One piece of an even grid. */
export const evenPiece = (all: Shown, cols: number, rows: number): Shown => ({
  w: Math.max(0, (all.w - GRID_GAP * (cols - 1)) / cols), h: Math.max(0, (all.h - GRID_GAP * (rows - 1)) / rows),
});

const ratio = () => (typeof window === 'undefined' ? 1 : window.devicePixelRatio || 1);
const decoding = new Turns(3);

interface PieceProps {
  item: PlayItem;
  /** The size it is shown at (the biggest it gets). */
  box: Shown;
  onError?: (e: SyntheticEvent) => void;
  /** Its real shape, once known. */
  onShape?: (w: number, h: number) => void;
}

/**
 * A picture: its thumbnail, and where that would be soft a copy decoded at the size it is shown at (in a worker,
 * fitpicture.ts), drawn over it. When it gets bigger, a sharper copy replaces it.
 */
export function FitStill({ item, box, onError, onShape }: PieceProps) {
  const canvas = useRef<HTMLCanvasElement>(null);
  /** The copy on the canvas and the file's own size (longest sides). */
  const [sharp, setSharp] = useState<{ long: number; natural: number } | null>(null);
  const [thumbLong, setThumbLong] = useState(0);
  const [noThumb, setNoThumb] = useState(!item.thumb);
  /** It can't be had that way (no worker, a file it can't read): the picture itself. */
  const [plain, setPlain] = useState(false);
  const natural = sharp?.natural || longSide(item);
  const need = coverNeed(box, aspectOf(item), ratio());
  const want = !plain && box.w > 0 && (sharp
    ? sharp.long < sharp.natural && need > sharp.long * 1.15
    : noThumb || ((thumbLong > 0 || natural > 0) && tooSoft(need, thumbLong, THUMB_LONG, natural, THUMB_STRETCH)));
  const now = useRef({ need, onShape });
  now.current = { need, onShape };
  useEffect(() => {
    if (!want) return;
    let live = true;
    void decoding.run(async () => {
      if (!live) return;
      const got = await bitmapToFit(item.src, now.current.need);
      const c = canvas.current;
      const ctx = live && got ? c?.getContext('bitmaprenderer') : null;
      if (!ctx || !c || !got) {
        got?.bmp.close();
        if (live) setPlain(true);
        return;
      }
      const long = Math.max(got.bmp.width, got.bmp.height);
      c.width = got.bmp.width;
      c.height = got.bmp.height;
      ctx.transferFromImageBitmap(got.bmp);
      setSharp({ long, natural: Math.max(got.natural.w, got.natural.h) });
      now.current.onShape?.(got.natural.w, got.natural.h);
    });
    return () => {
      live = false;
    };
  }, [want, sharp, item.src]);
  // Its memory goes with it, not when memory is next tidied up.
  useEffect(() => {
    const c = canvas.current;
    return () => {
      if (c && !c.isConnected) c.width = c.height = 0;
    };
  }, []);
  return (
    <>
      {!noThumb ? (
        <img src={item.thumb!} alt="" draggable={false} style={sharp ? { visibility: 'hidden' } : undefined} onError={() => setNoThumb(true)}
          onLoad={(e) => {
            const { naturalWidth: w, naturalHeight: h } = e.currentTarget;
            setThumbLong(Math.max(w, h));
            if (!sharp) onShape?.(w, h);
          }} />
      ) : plain && !sharp && <img src={item.src} alt="" draggable={false} onError={onError} onLoad={(e) => onShape?.(e.currentTarget.naturalWidth, e.currentTarget.naturalHeight)} />}
      <canvas ref={canvas} className="fit-sharp" aria-hidden="true" style={sharp ? undefined : { display: 'none' }} />
    </>
  );
}

/**
 * A video that plays (or a GIF that has a preview clip). In a small piece the preview clip, while that looks sharp
 * there; else the video itself, and it stays with that.
 */
export function WallVideo({ item, box, stopped, muted = true, clip = true, onError, onShape }: PieceProps & {
  stopped: boolean;
  muted?: boolean;
  /** Off: the video itself (one with sound, say: the clips are silent). */
  clip?: boolean;
}) {
  const need = coverNeed(box, aspectOf(item), ratio());
  const natural = longSide(item);
  const [real, setReal] = useState(() => !item.tiny || !clip || tooSoft(need, 0, CLIP_LONG, natural, CLIP_STRETCH));
  /** The clip's own size, once it is loaded (older clips are smaller). */
  const [has, setHas] = useState(0);
  const soft = !real && (!clip || tooSoft(need, has, CLIP_LONG, natural, has ? CLIP_STRETCH_ON : CLIP_STRETCH));
  useEffect(() => {
    if (soft) setReal(true);
  }, [soft]);
  if (real && item.kind === 'gif') return <WallGif src={item.src} stopped={stopped} onError={onError} onLoad={(e) => onShape?.(e.currentTarget.naturalWidth, e.currentTarget.naturalHeight)} />;
  return (
    <video ref={emptyWhenGone} data-play src={real ? item.src : item.tiny!} poster={item.thumb ?? undefined} muted={muted} loop autoPlay={!stopped} playsInline preload="auto"
      onError={real ? onError : () => setReal(true)}
      onLoadedMetadata={(e) => {
        const v = e.currentTarget;
        const long = Math.max(v.videoWidth, v.videoHeight);
        if (!real && tooSoft(need, long, CLIP_LONG, natural, CLIP_STRETCH)) return setReal(true);
        if (!real) setHas(long);
        else onShape?.(v.videoWidth, v.videoHeight);
        if (Number.isFinite(v.duration) && v.duration > 6) v.currentTime = Math.random() * (v.duration - 5);
      }} />
  );
}

/** GIFs that play at once on the walls (all of them together): each takes a decoder, as a video does. */
export const MAX_WALL_GIFS = 24;
let gifsPlaying = 0;

/** A GIF: it plays while there is a place, taken when its piece appears and given back when it goes; else a still. */
function GifPiece(props: PieceProps & { stopped: boolean }) {
  /** Null: not decided yet (before anything is drawn, so the still isn't decoded for nothing). */
  const [plays, setPlays] = useState<boolean | null>(null);
  useLayoutEffect(() => {
    if (gifsPlaying >= MAX_WALL_GIFS) return setPlays(false);
    gifsPlaying += 1;
    setPlays(true);
    return () => {
      gifsPlaying -= 1;
    };
  }, []);
  if (plays === null) return null;
  return plays ? <WallVideo {...props} /> : <FitStill {...props} />;
}

export function GridMedia({ item, play, stopped, box, onError, onShape }: PieceProps & { play: boolean; stopped: boolean }) {
  if (item.kind === 'video') {
    if (play) return <WallVideo item={item} box={box} stopped={stopped} onError={onError} onShape={onShape} />;
    if (item.thumb) return <img src={item.thumb} alt="" draggable={false} onError={onError} onLoad={(e) => onShape?.(e.currentTarget.naturalWidth, e.currentTarget.naturalHeight)} />;
    // No thumbnail (files on this PC): the video's own first frame.
    return <video ref={emptyWhenGone} onError={onError} src={item.src} muted playsInline preload="metadata" onLoadedMetadata={(e) => onShape?.(e.currentTarget.videoWidth, e.currentTarget.videoHeight)} />;
  }
  if (item.kind === 'gif') return <GifPiece item={item} box={box} stopped={stopped} onError={onError} onShape={onShape} />;
  if (item.kind === 'image') return <FitStill item={item} box={box} onError={onError} onShape={onShape} />;
  return item.thumb ? <img src={item.thumb} alt="" draggable={false} /> : <span className="grid-name">{item.name}</span>;
}
