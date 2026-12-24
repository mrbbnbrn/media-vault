// A playing tile of the grid: thumbnail → flip-book → preview clip (or the GIF
// itself) → the video itself, each taking over (with a short fade) once its
// first picture is actually on screen, so there is never a black flash. Players
// come from a shared pool (videopool.ts) and rest when the library can't be
// seen (previewgate.ts). Which layer a tile wants comes from the grid
// (previewplan.ts).

import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { mediaUrl, onLocked, previewUrl, tinyUrl } from '../api';
import { CLIP_FPS, clipVersion, FRAMES, frameTimes, playClip, stopClip, tinyToSource, useMadePreviews, wantCoverClip } from '../previews';
import { useOriginalPlace } from '../playslots';
import { PlayerPool } from '../videopool';
import type { Layer } from '../previewplan';
import { onPreviewsPaused, previewsPaused } from '../previewgate';

// ---- the player pool ------------------------------------------------------------------------

export function makePlayer(): HTMLVideoElement {
  const v = document.createElement('video');
  v.muted = true;
  v.defaultMuted = true;
  v.loop = true;
  v.playsInline = true;
  v.preload = 'auto';
  v.disablePictureInPicture = true;
  v.setAttribute('aria-hidden', 'true');
  v.dataset.gated = '1';
  return v;
}

export const players = new PlayerPool<HTMLVideoElement>(makePlayer);
onPreviewsPaused((p) => (p ? players.pauseAll() : players.resumeAll()));
if (previewsPaused()) players.pauseAll();
// Lock means lock: no player keeps a vault:// address or buffered frames.
void onLocked(() => players.clearAll()).catch(() => {});

/** For measurements in dev tools: `__mvPool.stats`. */
(globalThis as unknown as { __mvPool?: PlayerPool<HTMLVideoElement> }).__mvPool = players;

// ---- one pooled player inside a layer ---------------------------------------------------------------

/** Calls `onReady` once the first picture of `src` has been drawn. */
function PooledVideo(props: { src: string; role: 'tiny' | 'real' | 'card'; startAt?: () => number; onReady: (v: HTMLVideoElement) => void; onFail?: () => void; fit?: 'cover' | 'contain' }) {
  const slot = useRef<HTMLSpanElement>(null);
  const ready = useRef(props.onReady);
  ready.current = props.onReady;
  const failed = useRef(props.onFail);
  failed.current = props.onFail;
  useLayoutEffect(() => {
    const el = slot.current;
    if (!el) return;
    const v = players.acquire(props.src);
    v.dataset.layer = props.role;
    v.style.objectFit = props.fit ?? 'cover';
    let alive = true;
    const warm = v.src === props.src && v.readyState >= 1;
    if (!warm) v.src = props.src;
    const seekTo = () => {
      const t = props.startAt?.();
      if (t != null && Number.isFinite(t) && t > 0.05 && Number.isFinite(v.duration)) {
        try {
          v.currentTime = Math.min(t, Math.max(0, v.duration - 0.2));
        } catch {
          // not seekable yet
        }
      }
    };
    if (v.readyState >= 1) seekTo();
    else v.addEventListener('loadedmetadata', seekTo, { once: true });
    el.appendChild(v);
    const done = () => {
      if (alive) ready.current(v);
    };
    if (typeof v.requestVideoFrameCallback === 'function') {
      v.requestVideoFrameCallback(() => done());
    } else {
      v.addEventListener('playing', () => requestAnimationFrame(() => requestAnimationFrame(done)), { once: true });
    }
    const fail = () => alive && failed.current?.();
    v.addEventListener('error', fail);
    players.play(v);
    return () => {
      alive = false;
      v.removeEventListener('error', fail);
      v.removeEventListener('loadedmetadata', seekTo);
      players.release(v);
    };
  }, [props.src]); // eslint-disable-line react-hooks/exhaustive-deps
  return <span ref={slot} className="vslot" />;
}

// ---- flip-book --------------------------------------------------------------------------------------

/** A frame strip played as a flip-book, covering the tile like the video would. */
export function FlipBook(props: { id: number; w: number; h: number; aspect: number }) {
  const w = Math.max(props.w, props.h * props.aspect);
  const h = w / props.aspect;
  return (
    <span className="clip-frame" aria-hidden="true">
      <span className="clip" style={{ width: w, height: h, left: (props.w - w) / 2, top: (props.h - h) / 2, backgroundImage: `url("${previewUrl(props.id)}")` }}
        ref={(el) => {
          playClip(el);
          return () => {
            if (el) stopClip(el);
          };
        }} />
    </span>
  );
}

/** The video moment the flip-book shows right now (to carry on from there). */
function flipTime(duration: number): number {
  const i = Math.floor(performance.now() / (1000 / CLIP_FPS)) % FRAMES;
  return frameTimes(duration)[i] ?? 0;
}

// ---- a playing tile ----------------------------------------------------------------------------------

/**
 * What is stacked in a tile, by name: 'flip', 'gif', 'real', or 'tiny0', 'tiny1'… for the preview clip: one made
 * again while its tile plays (sharper) fades in over the old one, whose file is about to be deleted.
 */
const kindOf = (name: string) => name.replace(/\d+$/, '') as Layer;
const RANK: Record<Layer, number> = { thumb: 0, flip: 1, tiny: 2, gif: 2, real: 3 };
const FADE_MS = 240;
/** Tiles flying past in a fast scroll never start a player. */
export const SETTLE_MS = 160;

export function VideoPreview(props: {
  id: number;
  /** What the tile should show now. */
  layer: Layer;
  hasStrip: boolean;
  hasTiny: boolean;
  /** Which clip it is (previews.ts clipVersion). */
  clip?: number;
  /** The video (or the GIF) itself couldn't be played. */
  onCantPlay?: (id: number) => void;
  durationMs: number | null;
  w: number;
  h: number;
  aspect: number;
  fit?: 'cover' | 'contain';
  /** Start at once; otherwise only once the tile has stayed on screen a moment. */
  eager?: boolean;
}) {
  const [settled, setSettled] = useState(!!props.eager);
  useEffect(() => {
    if (settled) return;
    const t = setTimeout(() => setSettled(true), SETTLE_MS);
    return () => clearTimeout(t);
  }, [settled]);
  // `top`: the layer on screen; `under`: the one it replaced, kept for the fade.
  const [top, setTop] = useState('thumb');
  const [under, setUnder] = useState<string | null>(null);
  const [ready, setReady] = useState<Set<string>>(() => new Set());
  /** Couldn't be played: the next best is shown instead. */
  const [broken, setBroken] = useState<Set<string>>(() => new Set());
  const tinyEl = useRef<HTMLVideoElement | null>(null);
  const tiny = `tiny${props.clip ?? 0}`;
  const hasTiny = props.hasTiny && !broken.has(tiny);
  const still = props.hasStrip ? 'flip' : 'thumb';
  const wanted = props.layer === 'tiny' ? (hasTiny ? tiny : still) : props.layer;
  const want = !settled && !props.eager ? 'thumb' : broken.has(wanted) ? (hasTiny ? tiny : still) : wanted;
  const duration = (props.durationMs ?? 0) / 1000;

  // While the wanted layer loads, a lighter one stands in if it is better than what shows
  // (the mouse on a tile: the clip at once, then the video itself).
  const standIn = want === 'real' ? (hasTiny ? tiny : still) : kindOf(want) === 'tiny' ? still : 'thumb';
  const interim = standIn !== 'thumb' && !ready.has(want) && RANK[kindOf(top)] < RANK[kindOf(standIn)] ? standIn : null;

  // The wanted layer (or the stand-in) is ready: it fades in over the old one, which then goes.
  useEffect(() => {
    const next = want === 'thumb' || ready.has(want) ? want : interim && ready.has(interim) ? interim : null;
    if (!next || next === top) return;
    setUnder(top === 'thumb' ? null : top);
    setTop(next);
  }, [want, interim, ready, top]);
  // The old layer goes once the new one has faded in.
  useEffect(() => {
    if (!under) return;
    const t = setTimeout(() => setUnder(null), FADE_MS + 40);
    return () => clearTimeout(t);
  }, [under, top]);

  const mark = (l: string) => setReady((r) => (r.has(l) ? r : new Set(r).add(l)));
  const fail = (l: string) => {
    setBroken((b) => (b.has(l) ? b : new Set(b).add(l)));
    setTop((t) => (t === l ? 'thumb' : t));
    if (l === 'real' || l === 'gif') props.onCantPlay?.(props.id);
  };
  // A layer that goes away must show its first picture again before it counts as ready.
  const mounted = [...new Set([want, top, under, interim])].filter((l): l is string => l != null && l !== 'thumb').sort();
  const mountedKey = mounted.join(',');
  useEffect(() => {
    setReady((r) => ([...r].every((l) => mounted.includes(l)) ? r : new Set([...r].filter((l) => mounted.includes(l)))));
  }, [mountedKey]); // eslint-disable-line react-hooks/exhaustive-deps

  const realStart = () => {
    const tv = tinyEl.current;
    if (kindOf(top) === 'tiny' && tv && tv.isConnected && Number.isFinite(tv.currentTime)) return tinyToSource(tv.currentTime + 0.35, duration);
    if (top === 'flip') return flipTime(duration);
    return 0;
  };
  const inside = (l: string) => {
    switch (kindOf(l)) {
      case 'flip':
        return <FlipBook id={props.id} w={props.w} h={props.h} aspect={props.aspect} />;
      case 'gif':
        return <img className="live" src={mediaUrl(props.id)} alt="" draggable={false} style={{ objectFit: props.fit ?? 'cover' }} onLoad={() => mark(l)} onError={() => fail(l)} />;
      case 'real':
        return <PooledVideo src={mediaUrl(props.id)} role="real" fit={props.fit} startAt={realStart} onReady={() => mark(l)} onFail={() => fail(l)} />;
      default:
        return (
          <PooledVideo src={tinyUrl(props.id, Number(l.slice(4)))} role="tiny" fit={props.fit} onFail={() => fail(l)}
            onReady={(v) => {
              tinyEl.current = v;
              mark(l);
            }} />
        );
    }
  };
  return (
    <span className="vstack" aria-hidden="true" data-top={kindOf(top)}>
      {mounted.map((l) => (
        <span key={l} className={`vlayer${ready.has(l) ? ' ready' : ''}`} style={{ zIndex: l === top ? 2 : l === under ? 1 : 3 }}
          ref={l === 'flip' ? (el) => { if (el) mark('flip'); } : undefined}>
          {inside(l)}
        </span>
      ))}
    </span>
  );
}

/** A folder card's video cover: the still stays until the video's first picture is drawn. */
export function CoverVideo(props: {
  id: number;
  /** The small preview clip, when there is one (several cards playing at once); else the video itself. */
  light?: boolean;
  /** The mouse is on the card: it plays whatever the others do. */
  now?: boolean;
}) {
  /** The address whose first picture is there. */
  const [shown, setShown] = useState('');
  // (Chosen when it starts: pointing at a card that plays doesn't start it over.)
  const [light, setLight] = useState(!!props.light);
  // A clip made meanwhile (the first one, or a sharper one: the old one's file goes) is used at once.
  useMadePreviews();
  const clip = clipVersion(props.id);
  const wantsClip = !!props.light;
  /** Neither the clip nor the video itself plays: the still stays, and the place goes to another card. */
  const [broken, setBroken] = useState(false);
  useEffect(() => {
    if (!clip || !wantsClip) return;
    setLight(true);
    setBroken(false);
  }, [clip, wantsClip]);
  // No clip yet: one is made soon, and until then only a few cards play the video itself.
  const without = wantsClip && !light;
  useEffect(() => (without ? wantCoverClip(props.id) : undefined), [without, props.id]);
  const place = useOriginalPlace(without && !broken);
  const src = light ? tinyUrl(props.id, clip) : mediaUrl(props.id);
  return (
    <span className={`vlayer${shown === src ? ' ready' : ''}`} aria-hidden="true">
      {!broken && (!without || place || props.now) && (
        <PooledVideo src={src} role="card" onReady={() => setShown(src)} onFail={() => (light ? setLight(false) : setBroken(true))} />
      )}
    </span>
  );
}
