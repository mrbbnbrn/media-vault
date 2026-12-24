// Breathing grid: a grid of media where the piece under the mouse slowly grows
// and pushes its neighbours smaller, like a magnifying lens moving over it.
// Rows and columns resize smoothly and always fill the screen (breathing.ts).
// Every piece is laid out once at the biggest size it can get and then only
// moved and scaled, its picture scaled back so it is cropped, not squeezed:
// nothing is laid out or painted again while the lens moves.
// With no mouse for a few seconds the lens wanders slowly by itself. Pieces
// change now and then (never the one you point at). Only a few videos play
// (the ones nearest the lens). Double-click a piece to watch it alone.

import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { PlayItem } from '../media';
import { pickWeighted, swapKey } from './Wall';
import { approach, BREATH_SPEEDS, BREATH_STRENGTHS, coverSize, lensShares, mostShare, squeeze, trackAt, trackSpans, wanderAt, type BreathingSettings } from '../breathing';
import { aspectOf, GRID_GAP, GRID_MAX_VIDEOS, GridMedia, useBad, useHidden, useInner, usePauseVideos, usePointed } from './gridmedia';

interface Tile { item: PlayItem; gen: number }

const fitStyle = (s: { w: number; h: number }) => ({ width: s.w, height: s.h });

/** The mouse stops steering the lens after this long without moving (ms). */
const IDLE_MS = 3500;

export function BreathingGrid(props: { items: PlayItem[]; settings: BreathingSettings; paused: boolean; onOpen: (item: PlayItem) => void }) {
  const n = props.settings.size;
  const gain = BREATH_STRENGTHS.find((s) => s.id === props.settings.strength)?.gain ?? 1.1;
  const ref = useRef<HTMLDivElement>(null);
  const inner = useInner(ref);
  /** What every piece is laid out at: the biggest it can get. */
  const base = useMemo(() => {
    const most = mostShare(n, gain);
    const of = (px: number) => Math.max(1, Math.ceil((px - GRID_GAP * (n - 1)) * most));
    return { w: of(inner.w), h: of(inner.h) };
  }, [inner, n, gain]);
  const hidden = useHidden();
  const stopped = props.paused || hidden;
  const [tiles, setTiles] = useState<Tile[]>([]);
  const gen = useRef(0);
  const { usable, bad } = useBad(props.items, (key) => setTiles((cur) => swapKey(cur, key, usable(), () => gen.current++)));
  const [focus, setFocus] = useState(0);
  const pointed = usePointed();

  // Fill the grid when the source or size changes.
  useEffect(() => {
    const shown = new Set<string>();
    const t: Tile[] = [];
    for (let i = 0; i < n * n; i++) {
      const it = pickWeighted(usable(), shown);
      if (!it) break;
      shown.add(it.key);
      t.push({ item: it, gen: gen.current++ });
    }
    setTiles(t);
  }, [props.items, n]);

  // Swap one piece at a time (not the one you point at).
  const perTile = BREATH_SPEEDS.find((s) => s.id === props.settings.speed)?.perTile ?? 16;
  useEffect(() => {
    if (stopped || tiles.length === 0) return;
    const delay = ((perTile * 1000) / Math.max(1, tiles.length)) * (0.5 + Math.random());
    const t = setTimeout(() => {
      setTiles((cur) => {
        if (!cur.length) return cur;
        let i = Math.floor(Math.random() * cur.length);
        if (i === pointed.now()) i = (i + 1) % cur.length;
        const it = pickWeighted(usable(), new Set(cur.map((x) => x.item.key)));
        if (!it) return cur;
        const next = [...cur];
        next[i] = { item: it, gen: gen.current++ };
        return next;
      });
    }, delay);
    return () => clearTimeout(t);
  }, [tiles, stopped, perTile, props.items]);

  // The lens: follows the mouse, or wanders when the mouse is still or away.
  const mouse = useRef<{ x: number; y: number; t: number } | null>(null);
  const lens = useRef({ x: 0.5, y: 0.5 });
  const clock = useRef(Math.random() * 100);
  const tileEls = useRef<(HTMLElement | null)[]>([]);
  const fitEls = useRef<(HTMLElement | null)[]>([]);
  /** Shapes the files turned out to have (by the piece's number). */
  const shapes = useRef(new Map<number, number>());
  const [, setLearnt] = useState(0);
  const shapeOf = (t: Tile) => shapes.current.get(t.gen) ?? aspectOf(t.item);
  const drawn = useRef('');
  const apply = () => {
    const cols = lensShares(n, lens.current.x, gain);
    const rows = lensShares(n, lens.current.y, gain);
    const cell = trackAt(rows, lens.current.y) * n + trackAt(cols, lens.current.x);
    setFocus((f) => (f === cell ? f : cell));
    const xs = trackSpans(cols, inner.w, GRID_GAP);
    const ys = trackSpans(rows, inner.h, GRID_GAP);
    const key = [...xs, ...ys].map((t) => t.size.toFixed(2)).join();
    if (key === drawn.current || !inner.w) return;
    drawn.current = key;
    tiles.forEach((t, i) => {
      const x = xs[i % n];
      const y = ys[Math.floor(i / n)];
      const el = tileEls.current[i];
      const fit = fitEls.current[i];
      if (!el || !fit || !y) return;
      const q = squeeze(x.size, y.size, base, shapeOf(t));
      el.style.transform = `translate3d(${x.at.toFixed(2)}px, ${y.at.toFixed(2)}px, 0) scale(${q.sx.toFixed(5)}, ${q.sy.toFixed(5)})`;
      fit.style.transform = `translate(${q.x.toFixed(2)}px, ${q.y.toFixed(2)}px) scale(${q.ix.toFixed(5)}, ${q.iy.toFixed(5)})`;
    });
  };
  const applyRef = useRef(apply);
  applyRef.current = apply;
  // After every render (another picture, another size): in place before it is painted.
  useLayoutEffect(() => {
    drawn.current = '';
    applyRef.current();
  });
  const learn = (t: Tile) => (w: number, h: number) => {
    if (!w || !h || Math.abs(w / h / shapeOf(t) - 1) < 0.01) return;
    shapes.current.set(t.gen, w / h);
    setLearnt((x) => x + 1);
  };
  useEffect(() => {
    const here = new Set(tiles.map((t) => t.gen));
    for (const g of shapes.current.keys()) if (!here.has(g)) shapes.current.delete(g);
  }, [tiles]);
  useEffect(() => {
    if (stopped) return;
    let raf = 0;
    let last = performance.now();
    const frame = (now: number) => {
      const dt = Math.min(0.1, (now - last) / 1000);
      last = now;
      const m = mouse.current;
      const steering = m && Date.now() - m.t < IDLE_MS;
      if (!steering) clock.current += dt;
      const target = steering ? m : wanderAt(clock.current);
      const tau = steering ? 0.55 : 1.8;
      lens.current = { x: approach(lens.current.x, target.x, dt, tau), y: approach(lens.current.y, target.y, dt, tau) };
      applyRef.current();
      raf = requestAnimationFrame(frame);
    };
    raf = requestAnimationFrame(frame);
    return () => cancelAnimationFrame(raf);
  }, [stopped]);

  // The videos nearest the lens play; the rest show a still.
  const playing = useMemo(() => {
    const fr = Math.floor(focus / n);
    const fc = focus % n;
    return new Set(
      tiles.map((t, i) => ({ t, i, d: Math.hypot(Math.floor(i / n) - fr, (i % n) - fc) }))
        .filter((x) => x.t.item.kind === 'video')
        .sort((a, b) => a.d - b.d)
        .slice(0, GRID_MAX_VIDEOS)
        .map((x) => x.i),
    );
  }, [tiles, focus, n]);
  usePauseVideos(ref, stopped, tiles);

  const onMove = (e: React.PointerEvent<HTMLDivElement>) => {
    pointed.moved(e);
    const r = e.currentTarget.getBoundingClientRect();
    if (!r.width || !r.height) return;
    mouse.current = { x: (e.clientX - r.left) / r.width, y: (e.clientY - r.top) / r.height, t: Date.now() };
  };

  return (
    <div ref={ref} className="breathing" onPointerMove={onMove} onPointerLeave={() => { mouse.current = null; pointed.over(null); }}>
      {inner.w > 0 && tiles.map((t, i) => (
        <button key={i} type="button" data-item={t.item.key} className={`grid-tile${focus === i ? ' lens' : ''}`} title={`${t.item.name} — double-click to watch it alone`}
          ref={(el) => { tileEls.current[i] = el; }} style={{ width: base.w, height: base.h }}
          onPointerEnter={() => pointed.over(i)} onDoubleClick={() => props.onOpen(t.item)}>
          <div className="breath-fit" ref={(el) => { fitEls.current[i] = el; }} style={fitStyle(coverSize(base, shapeOf(t)))}>
            <div key={t.gen} className="grid-media">
              <GridMedia item={t.item} onError={bad(t.item)} play={playing.has(i)} stopped={stopped} box={base} onShape={learn(t)} />
            </div>
          </div>
        </button>
      ))}
    </div>
  );
}
