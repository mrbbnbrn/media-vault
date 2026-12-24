// Mosaic mode: the whole screen filled with pictures, GIFs and videos, each at
// its own shape (tall stays tall, wide stays wide), packed edge to edge in
// justified rows. Every few seconds one piece is swapped for a new one (by
// weight, no repeats on screen) and the others glide to their new places: laid
// out there at once, and only moved and scaled on the way (nothing is laid out or
// painted for every step). Pictures and videos are only as big as their piece
// needs (gridmedia.tsx).
// Only a few videos play at once (they take turns); sound, when on, plays for
// the piece under the mouse. Double-click a piece to watch it alone.

import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { PlayItem } from '../media';
import { pickWeighted } from './Wall';
import { GridMedia, useBad, usePointed, WallVideo } from './gridmedia';
import {
  chooseMosaic, glideFrom, MOSAIC_MAX_VIDEOS, MOSAIC_SPEEDS, mosaicPace, mosaicRows, orderByColour, packMosaic, polish, swapPiece,
  type Box, type Chooser, type MosaicSettings,
} from '../mosaic';
import { measureColours, onColours, rainbowOf, stopMeasuring } from '../colourcache';
import { ContextMenu, type MenuItem } from './Dialogs';
import { LockIcon } from './Icons';
import { onVaultClosed } from '../vaultclosed';
import './mosaic.css';

/** Shapes measured when the media loaded (for files whose size the vault does not know). */
const measured = new Map<string, number>();
onVaultClosed(() => measured.clear());

function aspectOf(i: PlayItem): number {
  const m = measured.get(i.key);
  if (m) return m;
  if (i.width && i.height && i.width > 0 && i.height > 0) return i.width / i.height;
  return i.kind === 'video' ? 16 / 9 : 4 / 3;
}

interface Piece {
  uid: number;
  item: PlayItem;
}

const MOVE_MS = 600;
const MOVE_EASE = 'cubic-bezier(0.22, 0.8, 0.24, 1)';
const reducedMotion = () => typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
/** How often the videos that play take turns (ms). */
const TURN_MS = 12_000;

export function MosaicWall(props: {
  items: PlayItem[];
  settings: MosaicSettings;
  volume: number;
  paused: boolean;
  onOpen: (item: PlayItem) => void;
  /** More for a piece's right-click menu. */
  more?: (item: PlayItem) => MenuItem[];
}) {
  const rows = mosaicRows(props.settings.size);
  const ref = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState({ w: 0, h: 0 });
  const [pieces, setPieces] = useState<Piece[]>([]);
  const [leaving, setLeaving] = useState<(Piece & { box: Box; plays: boolean })[]>([]);
  const [hover, setHover] = useState<number | null>(null);
  const pointed = usePointed();
  /** The piece that stays where it is: the one you point at, or the video you are listening to. */
  const staysRef = useRef<() => number | null>(() => null);
  staysRef.current = () => pointed.now() ?? (props.settings.sound && pieces.some((p) => p.uid === hover && p.item.kind === 'video') ? hover : null);
  const [hidden, setHidden] = useState(() => typeof document !== 'undefined' && document.hidden);
  const [turn, setTurn] = useState(0);
  const [shapeTick, setShapeTick] = useState(0);
  const uid = useRef(1);
  const fresh = useRef(new Set<number>());
  const stopped = props.paused || hidden;
  // Locked pieces (right-click): never swapped out, a locked video always plays, on loop. For this visit.
  const [locked, setLocked] = useState<Set<string>>(() => new Set());
  const lockedRef = useRef(locked);
  lockedRef.current = locked;
  const [menu, setMenu] = useState<{ x: number; y: number; item: PlayItem } | null>(null);
  const toggleLock = (key: string) => setLocked((l) => {
    const n = new Set(l);
    if (n.has(key)) n.delete(key);
    else n.add(key);
    return n;
  });

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const read = () => setSize((s) => (s.w === el.clientWidth && s.h === el.clientHeight ? s : { w: el.clientWidth, h: el.clientHeight }));
    const ro = new ResizeObserver(read);
    ro.observe(el);
    read();
    return () => ro.disconnect();
  }, []);

  useEffect(() => {
    const on = () => setHidden(document.hidden);
    document.addEventListener('visibilitychange', on);
    return () => document.removeEventListener('visibilitychange', on);
  }, []);

  // Colour flow (read through a ref, so turning it on or off re-sorts what is there instead of starting over).
  const colourOn = useRef(props.settings.colour);
  colourOn.current = props.settings.colour;
  const { usable, bad } = useBad(props.items, (key) => setPieces((cur) => {
    const i = cur.findIndex((p) => p.item.key === key);
    const keep = new Set([...lockedRef.current].filter((k) => k !== key));
    return i < 0 || !size.w ? cur : wrap(swapPiece(cur.map((p) => p.item), i, chooser, size.w, size.h, rows, keep), cur);
  }));
  const chooser = useMemo<Chooser<PlayItem>>(() => ({
    key: (i) => i.key,
    aspect: aspectOf,
    pick: (ex) => pickWeighted(usable(), ex),
    get colour() {
      return colourOn.current ? (i: PlayItem) => rainbowOf(i.key) : undefined;
    },
  }), [props.items]);

  const wrap = (list: PlayItem[], old: Piece[]): Piece[] => {
    // Keep the identity (and so the position animation) of pieces that stay.
    const byKey = new Map(old.map((p) => [p.item.key, p]));
    return list.map((item) => {
      const was = byKey.get(item.key);
      if (was) return was;
      const p = { uid: uid.current++, item };
      fresh.current.add(p.uid);
      return p;
    });
  };

  // A fresh screenful when the source or size setting changes.
  const ready = size.w > 0 && size.h > 0;
  useEffect(() => {
    if (!ready) return;
    setLeaving([]);
    // Locked pieces stay through a new screenful (when they are still in the source).
    setPieces((cur) => {
      const there = new Set(props.items.map((i) => i.key));
      const start = cur.filter((p) => lockedRef.current.has(p.item.key) && there.has(p.item.key)).map((p) => p.item);
      return wrap(chooseMosaic(chooser, size.w, size.h, rows, start, lockedRef.current), cur.filter((p) => start.includes(p.item)));
    });
  }, [chooser, rows, ready]); // eslint-disable-line react-hooks/exhaustive-deps

  const fit = useMemo(() => packMosaic(pieces.map((p) => aspectOf(p.item)), size.w, size.h, rows), [pieces, size.w, size.h, rows, shapeTick]); // eslint-disable-line react-hooks/exhaustive-deps

  // The window changed shape, or a piece turned out to have another shape: improve the fit.
  useEffect(() => {
    if (!ready || !pieces.length || fit.error < 0.015) return;
    setPieces((cur) => wrap(polish(cur.map((p) => p.item), chooser, size.w, size.h, rows, undefined, 40, lockedRef.current), cur));
  }, [size.w, size.h, shapeTick]); // eslint-disable-line react-hooks/exhaustive-deps

  const boxOf = useRef(new Map<number, Box>());
  const playingNow = useRef<ReadonlySet<number>>(new Set());
  pieces.forEach((p, i) => fit.boxes[i] && boxOf.current.set(p.uid, fit.boxes[i]));

  // Change pieces so each stays about as long as the speed says (the oldest go first).
  const stay = MOSAIC_SPEEDS.find((s) => s.id === props.settings.speed)?.stay ?? 15;
  const born = useRef(new Map<number, number>());
  useEffect(() => {
    if (stopped || !pieces.length || !ready) return;
    const now = Date.now();
    for (const p of pieces) if (!born.current.has(p.uid)) born.current.set(p.uid, now);
    const pace = mosaicPace(stay, pieces.length);
    const t = setTimeout(() => {
      const cur = pieces;
      const hv = staysRef.current();
      const keep = new Set([...cur.filter((p) => p.uid === hv).map((p) => p.item.key), ...locked]);
      const oldest = cur.filter((p) => p.uid !== hv && !locked.has(p.item.key))
        .map((p) => ({ p, t: (born.current.get(p.uid) ?? 0) + Math.random() * 1500 }))
        .sort((x, y) => x.t - y.t).slice(0, pace.count).map((x) => x.p.item.key);
      if (!oldest.length) return;
      let list = cur.map((p) => p.item);
      for (const key of oldest) {
        const i = list.findIndex((x) => x.key === key);
        if (i >= 0) list = swapPiece(list, i, chooser, size.w, size.h, rows, keep);
      }
      list = orderByColour(list, chooser, size.w, size.h, rows, new Set(cur.filter((p) => p.uid === hv).map((p) => p.item.key)));
      const next = wrap(list, cur);
      const stayIds = new Set(next.map((p) => p.uid));
      const gone = cur.filter((p) => !stayIds.has(p.uid)).map((p) => ({ ...p, box: boxOf.current.get(p.uid)!, plays: playingNow.current.has(p.uid) })).filter((p) => p.box);
      gone.forEach((p) => born.current.delete(p.uid));
      setLeaving((l) => [...l, ...gone]);
      setTimeout(() => setLeaving((l) => l.filter((x) => !gone.includes(x))), MOVE_MS + 100);
      setPieces(next);
    }, pace.gap * 1000 * (0.85 + Math.random() * 0.3));
    return () => clearTimeout(t);
  }, [pieces, stopped, stay, chooser, size.w, size.h, rows, ready, locked]); // eslint-disable-line react-hooks/exhaustive-deps

  // Colour flow: measure the colours of what is on screen (then the rest, from thumbnails), and
  // when new ones are in (or it is turned on), sort the rows by colour; the pieces glide there.
  const colour = props.settings.colour;
  useEffect(() => {
    if (!colour || !pieces.length) return;
    measureColours(pieces.map((p) => p.item), props.items);
  }, [colour, pieces, props.items]);
  useEffect(() => () => stopMeasuring(), []);
  const resort = useRef<() => void>(() => {});
  resort.current = () => {
    if (!colourOn.current || !ready) return;
    setPieces((cur) => {
      const hv = staysRef.current();
      const keep = new Set(cur.filter((p) => p.uid === hv).map((p) => p.item.key));
      const list = orderByColour(cur.map((p) => p.item), chooser, size.w, size.h, rows, keep);
      return list.every((it, i) => it === cur[i].item) ? cur : wrap(list, cur);
    });
  };
  useEffect(() => onColours(() => resort.current()), []);
  useEffect(() => {
    if (colour) resort.current();
  }, [colour]);

  // Videos take turns playing.
  const videoCount = pieces.filter((p) => p.item.kind === 'video').length;
  useEffect(() => {
    if (stopped || videoCount <= MOSAIC_MAX_VIDEOS) return;
    const t = setInterval(() => setTurn((x) => x + 1), TURN_MS);
    return () => clearInterval(t);
  }, [stopped, videoCount]);
  const playing = useMemo(() => {
    const vids = pieces.filter((p) => p.item.kind === 'video').map((p) => p.uid);
    const set = new Set<number>();
    if (hover != null && vids.includes(hover)) set.add(hover);
    // Locked videos always play (they count towards the limit, but never wait their turn).
    for (const p of pieces) if (p.item.kind === 'video' && locked.has(p.item.key) && set.size < MOSAIC_MAX_VIDEOS) set.add(p.uid);
    const off = vids.length ? (turn * Math.max(1, Math.floor(MOSAIC_MAX_VIDEOS / 2))) % vids.length : 0;
    for (let k = 0; k < vids.length && set.size < MOSAIC_MAX_VIDEOS; k++) set.add(vids[(off + k) % vids.length]);
    return set;
  }, [pieces, turn, hover, locked]);

  playingNow.current = playing;

  // Pieces whose place or size changed glide there from where they are now (also in the middle of a glide).
  const els = useRef(new Map<number, HTMLElement>());
  const placed = useRef(new Map<number, { box: Box; glide: Animation | null }>());
  useLayoutEffect(() => {
    const moves: { uid: number; el: HTMLElement; from: Box; to: Box }[] = [];
    pieces.forEach((p, i) => {
      const to = fit.boxes[i];
      const el = els.current.get(p.uid);
      const was = placed.current.get(p.uid);
      if (!to || !el || (was && was.box.x === to.x && was.box.y === to.y && was.box.w === to.w && was.box.h === to.h)) return;
      let from = was?.box;
      if (was?.glide?.playState === 'running') {
        const m = new DOMMatrixReadOnly(getComputedStyle(el).transform);
        from = { x: m.e, y: m.f, w: was.box.w * m.a, h: was.box.h * m.d };
      }
      if (from) moves.push({ uid: p.uid, el, from, to });
      else placed.current.set(p.uid, { box: to, glide: null });
    });
    const still = reducedMotion();
    for (const { uid: id, el, from, to } of moves) {
      placed.current.get(id)?.glide?.cancel();
      const g = glideFrom(from, to);
      const glide = still || !el.animate ? null : el.animate([
        { transform: `translate(${g.x}px, ${g.y}px) scale(${g.sx}, ${g.sy})` },
        { transform: `translate(${to.x}px, ${to.y}px) scale(1, 1)` },
      ], { duration: MOVE_MS, easing: MOVE_EASE });
      placed.current.set(id, { box: to, glide });
    }
    const here = new Set(pieces.map((p) => p.uid));
    for (const id of placed.current.keys()) if (!here.has(id)) placed.current.delete(id);
  }, [fit, pieces]);

  // Pause or resume the videos.
  useEffect(() => {
    ref.current?.querySelectorAll<HTMLVideoElement>('video[data-play]').forEach((v) => (stopped ? v.pause() : v.play().catch(() => {})));
  }, [stopped, playing, pieces]);
  useEffect(() => {
    ref.current?.querySelectorAll<HTMLVideoElement>('video[data-play]').forEach((v) => { v.volume = Math.max(0, Math.min(1, props.volume)); });
  }, [props.volume, playing, pieces]);

  const learnShape = (item: PlayItem, w: number, h: number) => {
    if (!w || !h) return;
    const a = w / h;
    if (Math.abs(a / aspectOf(item) - 1) > 0.02) {
      measured.set(item.key, a);
      setShapeTick((x) => x + 1);
    }
  };

  // New pieces fade in; they stop counting as new once they have.
  useEffect(() => {
    if (!fresh.current.size) return;
    const t = setTimeout(() => fresh.current.clear(), MOVE_MS + 200);
    return () => clearTimeout(t);
  }, [pieces]);

  const media = (p: Piece, box: Box, plays: boolean) => {
    const it = p.item;
    const shape = (w: number, h: number) => learnShape(it, w, h);
    // With sound on, the videos themselves play (their preview clips are silent).
    if (it.kind === 'video' && plays)
      return <WallVideo item={it} box={box} stopped={stopped} muted={!(props.settings.sound && hover === p.uid && !stopped)} clip={!props.settings.sound} onError={bad(it)} onShape={shape} />;
    return <GridMedia item={it} box={box} play={false} stopped={stopped} onError={bad(it)} onShape={shape} />;
  };

  // One list, always in the order the pieces came: an element that is moved in the page would stop its video, and one
  // that leaves fades out as it is (nothing is loaded again for it).
  const all = [
    ...pieces.flatMap((p, i) => (fit.boxes[i] ? [{ p, b: fit.boxes[i], gone: null as null | (typeof leaving)[number] }] : [])),
    ...leaving.filter((l) => !pieces.some((p) => p.uid === l.uid)).map((l) => ({ p: l as Piece, b: l.box, gone: l })),
  ].sort((x, y) => x.p.uid - y.p.uid);
  const style = (b: Box) => ({ width: b.w, height: b.h, transform: `translate(${b.x}px, ${b.y}px)` });
  return (
    <div ref={ref} className={`mosaic${props.settings.sound ? ' sound' : ''}`} onPointerMove={(e) => pointed.moved(e)} onPointerLeave={() => { setHover(null); pointed.over(null); }}>
      {all.map(({ p, b, gone }) => {
        const isLocked = !gone && locked.has(p.item.key);
        return (
          <button key={p.uid} type="button" data-item={gone ? undefined : p.item.key} tabIndex={gone ? -1 : undefined} aria-hidden={gone ? true : undefined}
            ref={(el) => { if (el) els.current.set(p.uid, el); else els.current.delete(p.uid); }}
            className={`mosaic-piece${gone ? ' leaving' : fresh.current.has(p.uid) ? ' entering' : ''}${!gone && hover === p.uid ? ' hover' : ''}${isLocked ? ' locked' : ''}`}
            style={style(b)} title={`${p.item.name}${isLocked ? ' (locked)' : ''} — double-click to watch it alone, right-click to ${isLocked ? 'unlock' : 'lock'}`}
            onPointerEnter={() => { setHover(p.uid); pointed.over(p.uid); }} onDoubleClick={() => props.onOpen(p.item)}
            onContextMenu={(e) => {
              e.preventDefault();
              e.stopPropagation();
              setMenu({ x: e.clientX, y: e.clientY, item: p.item });
            }}>
            {media(p, b, gone ? gone.plays : playing.has(p.uid))}
            {isLocked && <span className="mosaic-lock" aria-label="Locked"><LockIcon size={13} /></span>}
          </button>
        );
      })}
      {menu && (
        <ContextMenu x={menu.x} y={menu.y} title={menu.item.name} onClose={() => setMenu(null)}
          items={[locked.has(menu.item.key)
            ? { label: 'Unlock', hint: 'it changes again like the others', onSelect: () => toggleLock(menu.item.key) }
            : { label: 'Lock this one', hint: 'keeps playing on loop', onSelect: () => toggleLock(menu.item.key) }, ...(props.more?.(menu.item) ?? [])]} />
      )}
    </div>
  );
}
