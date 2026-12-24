// Thumbnail grid that only draws the tiles on screen, so 10,000+ items scroll
// smoothly. Click to select (Ctrl/Shift for more), double-click to open, and
// drag a selection onto any folder to move it there.
//
// Layouts: equal tiles ("grid") or every item at its true shape ("shape"),
// optionally in groups with a header (the timeline's months).

import { isPhoneOriginal, typeBadge } from '../phoneoriginal';
import { preloadHovered } from '../picturecache';
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { itemThumbUrl, mediaUrl, smallEnough, thumbUrl, type FaceBox, type Item } from '../api';
import { formatBytes } from '../theme';
import { count } from '../text';
import { ComesUp, shownWeight } from '../howoften';
// ---- video previews (VideoPreview.tsx, previewplan.ts) ----
import { clipVersion, preferPreviews, useMadePreviews } from '../previews';
import { gridLayers, HOVER_SETTLE_MS, KEEP_PX, lightGif, type GridWant, type Layer } from '../previewplan';
import { onPreviewsPaused, previewsPaused } from '../previewgate';
import { setPreviewsPlaying } from '../bgpace';
import { VideoPreview } from './VideoPreview';
// ---- end video previews ----
import { drawnKey, drawnRange, headerDrawn, layoutGrid, nearScreen, type GridView, type Group, HEADER_H, GAP } from '../gridlayout';
import { startMoveDrag } from '../dragmove';
import { formatTime } from '../media';
import { BrokenIcon, HeartIcon } from './Icons';
import { storedOnly } from '../kinds';
import { StoredTileFace } from './StoredItems';
import { AltEnlarge } from './AltEnlarge';
import { Minimap, MINIMAP_RESERVE } from './Minimap';
import { wantsMinimap, watchedShare } from '../tilemaths';
import { resumeOf, useResumeChanges } from '../resumebus';
import { clickPick, MemberStore, moveFrom, movePick, useMember } from '../selection';
import { useGridReveal } from '../viewerflip';
import { FAR_PX, lookAheadStep, ON_SCREEN, thumbQueue, tilePriority } from '../loadqueue';
import * as thumbCache from '../thumbcache';
import { sketchUrl } from '../sketch';
import { thumbVersion, useThumbVersion } from '../thumbver';
import { noLayerOpen } from '../keylayers';

/** Should this tile play its video / GIF right now? (Always muted.) */
function live(it: Item, mode: 'all' | 'hover' | 'off', hover: number | null): boolean {
  if (mode === 'off' || it.thumb === 'failed' || (it.kind !== 'video' && it.kind !== 'gif')) return false;
  return mode === 'all' || hover === it.id;
}

/** A scroll faster than this (px per ms) is a fling: nothing new starts to play or load. It ends below two thirds of it. */
const FLING_SPEED = 3;

/** Memoised: it draws again only when one of its props changes (the library keeps them steady). */
export const MediaGrid = memo(function MediaGrid(props: {
  items: Item[];
  /** Items per row. */
  columns: number;
  selected: Set<number>;
  /** additive: Ctrl or Shift was held, so other selected things (folders) stay selected. */
  onSelect: (sel: Set<number>, anchor: number | null, additive: boolean) => void;
  anchor: number | null;
  onOpen: (item: Item) => void;
  onDropOnFolder?: (ids: number[], target: string) => void;
  onContext: (e: React.MouseEvent, item: Item) => void;
  /** Videos and GIFs play (muted) in the grid: all on screen, only the hovered one, or none. */
  preview: 'all' | 'hover' | 'off';
  /** The hovered video/GIF shows uncropped (grid mode only). */
  wholeOnHover?: boolean;
  /** Tiles play their clip; 'auto': the video itself under the mouse, 'tiny': the clip there too. */
  previewQuality?: 'auto' | 'tiny';
  layout?: 'grid' | 'shape';
  groups?: Group[];
  scroller: React.RefObject<HTMLElement | null>;
  /** The item the arrow keys move from (always the last one selected; not drawn separately). */
  cursor?: number | null;
  onCursor?: (id: number | null) => void;
  onQuickLook?: (item: Item) => void;
  /** Arrow keys etc. are on (off while a dialog or quick look is open). */
  keyboard?: boolean;
  /** Scroll this item into view and select it, once it is in the list. `onRevealed` is told when that is done. */
  reveal?: { id: number; n: number } | null;
  onRevealed?: (n: number) => void;
  /** Name, size and length along the bottom of the hovered tile. */
  hoverInfo?: boolean;
  /** Faces per item (face boxes / face-aware cropping). */
  faces?: Map<number, FaceBox[]>;
  faceBoxes?: boolean;
  faceCrop?: boolean;
  /** Person folder id → name, for the tags on face boxes. */
  personName?: (id: number) => string | undefined;
  /** Cut (Ctrl+X) items show faded. */
  dimmed?: Set<number>;
  /** Also called when an item drag starts (drag out of the window to Explorer). */
  onDragStart?: (e: React.PointerEvent, ids: number[]) => void;
  /** Space between tiles (re-layout when it changes). */
  gap?: number;
  /**
   * Filled with a function giving the items whose tiles meet a rectangle (window
   * coordinates), from the layout itself: tiles not drawn right now (scrolled away) count too.
   */
  hitTest?: React.MutableRefObject<((r: { left: number; top: number; right: number; bottom: number }) => number[]) | null>;
  /** The overview strip beside the scrollbar (long grids only). */
  minimap?: boolean;
  /** What the scroll preview says at an item (month, first letters…); groups' labels win. */
  minimapLabel?: (it: Item) => string | null;
}) {
  const [hover, setHover] = useState<number | null>(null);
  const ref = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(800);
  // What the grid is drawn for. It isn't set for every step of a scroll, only when something would be drawn
  // differently (gridlayout.ts drawnKey); `viewNow` is always where the scroll really is.
  const [view, setView] = useState<GridView>({ top: 0, bottom: 1200, dir: 1, ahead: 600, fling: false });
  const viewNow = useRef(view);
  /** From the last drawing: tiles still wait for their thumbnail (their turn depends on how far away they are)… */
  const waiting = useRef(false);
  /** …and the uncropped picture is up (it is kept inside the view). */
  const popUp = useRef(false);
  // Thumbnails made (again) while this grid shows: how many times, so a remade one (e.g. after a saved rotation) loads afresh.
  const mode = props.layout ?? 'grid';
  useResumeChanges();

  // Tiles are drawn by <Tile> (memoised): a tile redraws only when something
  // about it changes. Whether it is selected comes from this store, which
  // tells just the tiles whose state changed (a click redraws two tiles).
  const selStore = useMemo(() => new MemberStore(), []);
  useLayoutEffect(() => {
    selStore.set(props.selected);
  }, [props.selected, selStore]);
  // Thumbnails that came in by themselves, past the kept copies (QueuedThumb's last resort), or failed: like
  // the kept ones (thumbcache.ts), their tile no longer needs its (scroll-dependent) queue priority.
  const loaded = useRef(new Set<string>());
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    // load / error don't bubble, but they do pass ancestors in the capture phase.
    const seen = (e: Event) => {
      const t = e.target as HTMLElement;
      if (t instanceof HTMLImageElement && t.classList.contains('thumb')) loaded.current.add(t.getAttribute('src') ?? '');
    };
    el.addEventListener('load', seen, true);
    el.addEventListener('error', seen, true);
    return () => {
      el.removeEventListener('load', seen, true);
      el.removeEventListener('error', seen, true);
    };
  }, []);

  // A thumbnail made while the grid shows: only its own tile draws again (thumbver.ts).
  // ---- video previews ----
  const made = useMadePreviews();
  const paused = useSyncExternalStore(onPreviewsPaused, previewsPaused);
  /** Tiles playing at the last draw, and what each showed: they go on with it (no swapping back and forth while scrolling). */
  const playingNow = useRef<ReadonlyMap<number, Layer>>(new Map());
  /** The tile the mouse has rested on for a moment. */
  const [rested, setRested] = useState<number | null>(null);
  useEffect(() => {
    if (hover == null) return;
    const t = setTimeout(() => setRested(hover), HOVER_SETTLE_MS);
    return () => {
      clearTimeout(t);
      setRested(null);
    };
  }, [hover]);
  // ---- end video previews ----

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setWidth(el.clientWidth));
    ro.observe(el);
    setWidth(el.clientWidth);
    return () => ro.disconnect();
  }, []);

  const layout = useMemo(
    () => layoutGrid(props.items, width, Math.max(40, (width + GAP) / Math.max(1, props.columns) - GAP - 0.01), mode, props.groups),
    [props.items, width, props.columns, mode, props.groups, props.gap],
  );

  useEffect(() => {
    const sc = props.scroller.current;
    const el = ref.current;
    if (!sc || !el) return;
    // Scroll speed (px per ms, smoothed): the faster it goes, the further ahead tiles are drawn and their thumbnails asked for.
    let lastT = 0;
    let lastY = sc.scrollTop;
    let speed = 0;
    let dir = 1;
    let ahead = 600;
    let fling = false;
    let idle: ReturnType<typeof setTimeout> | null = null;
    let drawn = '';
    let drawnTop = 0;
    const draw = (v: GridView) => {
      drawn = drawnKey(layout, v, KEEP_PX);
      drawnTop = v.top;
      setView(v);
    };
    const update = () => {
      const now = performance.now();
      const y = sc.scrollTop;
      const dt = now - lastT;
      speed = lastT && dt > 0 && dt < 250 ? speed * 0.6 + ((y - lastY) / dt) * 0.4 : 0;
      if (Math.abs(speed) > 0.05) dir = speed > 0 ? 1 : -1;
      lastT = now;
      lastY = y;
      const top = el.getBoundingClientRect().top - sc.getBoundingClientRect().top + sc.scrollTop;
      const t = sc.scrollTop - top;
      // Further ahead as it gets faster; back to normal once it rests.
      ahead = Math.max(ahead, lookAheadStep(speed));
      fling = Math.abs(speed) > (fling ? (FLING_SPEED * 2) / 3 : FLING_SPEED);
      const v = { top: t, bottom: t + sc.clientHeight, dir, ahead, fling };
      viewNow.current = v;
      if (popUp.current || (waiting.current && Math.abs(t - drawnTop) > FAR_PX / 2) || drawnKey(layout, v, KEEP_PX) !== drawn) draw(v);
      if (idle) clearTimeout(idle);
      idle = setTimeout(() => {
        speed = 0;
        ahead = 600;
        fling = false;
        const at = { ...viewNow.current, ahead, fling };
        viewNow.current = at;
        if (at.top !== drawnTop || drawnKey(layout, at, KEEP_PX) !== drawn) draw(at);
      }, 300);
    };
    // At most once per frame (scroll events can come faster than the screen draws).
    let frame = 0;
    const onScroll = () => {
      if (!frame) frame = requestAnimationFrame(() => {
        frame = 0;
        update();
      });
    };
    update();
    sc.addEventListener('scroll', onScroll, { passive: true });
    window.addEventListener('resize', onScroll);
    return () => {
      if (idle) clearTimeout(idle);
      cancelAnimationFrame(frame);
      sc.removeEventListener('scroll', onScroll);
      window.removeEventListener('resize', onScroll);
    };
  }, [props.scroller, layout]);

  // Bring an item into view (only scrolls if it isn't already visible).
  // Always the latest layout: the key handler below keeps the first render's copy of this function.
  const layoutNow = useRef(layout);
  layoutNow.current = layout;
  const itemsNow = useRef(props.items);
  itemsNow.current = props.items;
  if (props.hitTest) {
    props.hitTest.current = (r) => {
      const el = ref.current;
      if (!el) return [];
      const g = el.getBoundingClientRect();
      const out: number[] = [];
      layoutNow.current.boxes.forEach((b, i) => {
        if (!b) return;
        const left = g.left + b.x;
        const top = g.top + b.y;
        if (left + b.w > r.left && left < r.right && top + b.h > r.top && top < r.bottom) out.push(itemsNow.current[i].id);
      });
      return out;
    };
  }
  const bringIntoView = (i: number, centre = false) => {
    const sc = props.scroller.current;
    const el = ref.current;
    const b = layoutNow.current.boxes[i];
    if (!sc || !el || !b) return;
    const top = el.getBoundingClientRect().top - sc.getBoundingClientRect().top + sc.scrollTop;
    const y0 = top + b.y;
    const y1 = y0 + b.h;
    if (y0 < sc.scrollTop + 8) sc.scrollTop = centre ? y0 - sc.clientHeight / 3 : y0 - 8;
    else if (y1 > sc.scrollTop + sc.clientHeight - 8) sc.scrollTop = centre ? y0 - sc.clientHeight / 3 : y1 - sc.clientHeight + 8;
  };
  const revealing = useRef<{ n: number; stop: () => void } | null>(null);
  useEffect(() => () => revealing.current?.stop(), []);
  useEffect(() => {
    const r = props.reveal;
    const sc = props.scroller.current;
    // (Not in the list yet: looked for again each time the list changes.)
    if (!r || !sc || revealing.current?.n === r.n || !props.items.some((x) => x.id === r.id)) return;
    revealing.current?.stop();
    const show = () => {
      const i = itemsNow.current.findIndex((x) => x.id === r.id);
      if (i >= 0) bringIntoView(i, true);
    };
    show();
    // What comes in above the grid a moment later (folder cards, the banner) can push it away: looked at again,
    // until you scroll yourself.
    const frame = requestAnimationFrame(show);
    const timers = [200, 600].map((ms) => setTimeout(show, ms));
    const stop = () => {
      cancelAnimationFrame(frame);
      timers.forEach(clearTimeout);
      sc.removeEventListener('wheel', stop);
      sc.removeEventListener('pointerdown', stop);
      window.removeEventListener('keydown', stop, true);
    };
    sc.addEventListener('wheel', stop, { passive: true });
    sc.addEventListener('pointerdown', stop, { passive: true });
    window.addEventListener('keydown', stop, true);
    timers.push(setTimeout(stop, 700));
    revealing.current = { n: r.n, stop };
    // Selected (ring and tick), so nothing else needs to flash.
    props.onSelect(new Set([r.id]), r.id, false);
    props.onCursor?.(r.id);
    props.onRevealed?.(r.n);
  }, [props.reveal?.n, props.items]); // eslint-disable-line react-hooks/exhaustive-deps

  // Closing the viewer: scroll the item's tile into view right away and say where it is (viewerflip.ts).
  useGridReveal((id) => {
    const i = props.items.findIndex((x) => x.id === id);
    const el = ref.current;
    const b = layout.boxes[i];
    if (i < 0 || !el || !b) return null;
    bringIntoView(i);
    const g = el.getBoundingClientRect();
    return { left: g.left + b.x, top: g.top + b.y, width: b.w, height: b.h };
  });

  // Keyboard: arrows move the selection (Shift extends it), Enter opens,
  // Space = quick look. What is highlighted is always what is selected.
  const keyState = useRef({ props, layout });
  keyState.current = { props, layout };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const { props: p, layout: L } = keyState.current;
      if (!p.keyboard || !p.items.length || e.defaultPrevented) return;
      // Something open on top (a menu, a dialog, the river…) has the keys (keylayers.ts).
      if (!noLayerOpen() || (e.target as HTMLElement).closest('input, textarea, select, [role=dialog]')) return;
      const k = e.key;
      if (!['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Enter', ' ', 'Home', 'End', 'PageUp', 'PageDown', 'ContextMenu', 'F10'].includes(k) || e.altKey) return;
      if (k === 'F10' && !e.shiftKey) return;
      // Start from the last selected item; if the selection moved elsewhere, from a selected one.
      const order = p.items.map((x) => x.id);
      const cur = moveFrom(order, p.selected, p.cursor ?? null);
      if (k === 'Enter') {
        if (cur >= 0) {
          e.preventDefault();
          p.onOpen(p.items[cur]);
        }
        return;
      }
      if (k === ' ') {
        e.preventDefault();
        if (cur >= 0) p.onQuickLook?.(p.items[cur]);
        return;
      }
      // The menu key or Shift+F10: the right-click menu of the selected tile.
      if (k === 'ContextMenu' || k === 'F10') {
        if (cur < 0) return;
        e.preventDefault();
        const el = ref.current?.querySelector<HTMLElement>(`[data-item="${p.items[cur].id}"]`);
        if (!el) return;
        const r = el.getBoundingClientRect();
        el.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.left + r.width / 2, clientY: r.top + Math.min(r.height / 2, 40) }));
        return;
      }
      e.preventDefault();
      let next = cur;
      if (k === 'Home') next = 0;
      else if (k === 'End') next = p.items.length - 1;
      else if (k === 'PageUp' || k === 'PageDown') {
        // A screenful up / down, staying in the same column as near as possible.
        const page = (p.scroller.current?.clientHeight ?? 600) - 40;
        const b = L.boxes[Math.max(0, cur)];
        const want = b.y + (k === 'PageDown' ? page : -page);
        const cx = b.x + b.w / 2;
        let best = cur < 0 ? 0 : cur;
        let bestD = Infinity;
        L.boxes.forEach((o, j) => {
          const d = Math.abs(o.y - want) * 4 + Math.abs(o.x + o.w / 2 - cx);
          if (d < bestD) { bestD = d; best = j; }
        });
        next = best;
      } else if (cur < 0) next = 0;
      else if (k === 'ArrowLeft') next = Math.max(0, cur - 1);
      else if (k === 'ArrowRight') next = Math.min(p.items.length - 1, cur + 1);
      else {
        // Up / down: the nearest item in the row above / below.
        const b = L.boxes[cur];
        const cx = b.x + b.w / 2;
        let best = -1;
        let bestRow = k === 'ArrowUp' ? -Infinity : Infinity;
        let bestDx = Infinity;
        L.boxes.forEach((o, j) => {
          const below = o.y > b.y + 1;
          const above = o.y < b.y - 1;
          if ((k === 'ArrowDown' && !below) || (k === 'ArrowUp' && !above)) return;
          const dx = Math.abs(o.x + o.w / 2 - cx);
          const closerRow = k === 'ArrowDown' ? o.y < bestRow - 1 : o.y > bestRow + 1;
          const sameRow = Math.abs(o.y - bestRow) <= 1;
          if (closerRow || (sameRow && dx < bestDx)) {
            best = j;
            bestRow = o.y;
            bestDx = dx;
          }
        });
        if (best >= 0) next = best;
      }
      const id = p.items[next].id;
      const picked = movePick(order, p.anchor, id, e.shiftKey);
      p.onSelect(picked.selected, picked.anchor, picked.additive);
      p.onCursor?.(picked.cursor);
      bringIntoView(next);
      // Keyboard focus follows the selection, so no second outline stays behind
      // on the tile that was clicked before.
      requestAnimationFrame(() => {
        const el = ref.current?.querySelector<HTMLElement>(`[data-item="${id}"]`);
        if (el && el !== document.activeElement) el.focus({ preventScroll: true });
      });
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []); // eslint-disable-line react-hooks/exhaustive-deps

  const [from, to] = drawnRange(layout.boxes, view);
  // ---- video previews: what each playing tile shows (previewplan.ts) ----
  const quality = props.previewQuality ?? 'auto';
  const hasStrip = (it: Item) => it.preview || !!made.get(it.id)?.has('strip');
  const hasTiny = (it: Item) => !!it.tiny || !!made.get(it.id)?.has('tiny');
  // Files this PC can't play (found out by trying): they don't keep the few places from others.
  const [broken, setBroken] = useState<ReadonlySet<number>>(() => new Set());
  const cantPlay = useCallback((id: number) => setBroken((b) => (b.has(id) ? b : new Set(b).add(id))), []);
  // Only tiles on screen start to play; those playing go on until they are well out of it, also
  // while scrolling fast, when no new ones start.
  const plays = (it: Item, i: number) => {
    if (!live(it, props.preview, hover)) return false;
    const near = nearScreen(layout.boxes[i], view, KEEP_PX);
    return playingNow.current.has(it.id) ? near > 0 : near === 2 && !view.fling;
  };
  const wants: GridWant[] = [];
  const mid = (view.top + view.bottom) / 2;
  for (let i = from; i < to; i++) {
    const it = props.items[i];
    if ((it.kind !== 'video' && it.kind !== 'gif') || !plays(it, i)) continue;
    const b = layout.boxes[i];
    wants.push({
      id: it.id, kind: it.kind, hasTiny: hasTiny(it), hasStrip: hasStrip(it), light: it.kind === 'gif' && lightGif(it),
      hovered: rested === it.id, rank: Math.abs(b.y + b.h / 2 - mid),
      onScreen: nearScreen(b, view, 0) === 2, cantPlay: broken.has(it.id),
    });
  }
  // One item per row (scroll mode): its tile is as big as the viewer, so the one in the middle plays the video itself.
  if (props.columns === 1 && wants.length && !wants.some((x) => x.hovered)) wants.reduce((a, b) => (b.rank < a.rank ? b : a)).hovered = true;
  const layers = gridLayers(wants, playingNow.current, quality);
  // (GIFs playing as they are can't be paused: they go while nobody sees them.)
  if (paused) for (const [id, l] of layers) if (l === 'gif') layers.set(id, 'thumb');
  useLayoutEffect(() => {
    playingNow.current = layers;
  });
  const wantKey = wants.map((x) => `${x.id}${x.hasTiny ? 't' : ''}${x.hasStrip ? 's' : ''}`).join(',');
  useEffect(() => {
    // What these still need is made first.
    const near = [...wants].sort((a, b) => a.rank - b.rank);
    preferPreviews(near.map((x) => x.id), near.filter((x) => !x.hasTiny && !x.light).map((x) => x.id));
  }, [wantKey]); // eslint-disable-line react-hooks/exhaustive-deps
  // Background work goes easier while something plays (said a moment later: the mouse passing over a tile isn't watching).
  const moving = !paused && [...layers.values()].some((l) => l === 'tiny' || l === 'gif' || l === 'real');
  useEffect(() => {
    const t = setTimeout(() => setPreviewsPlaying(moving), moving ? 300 : 1000);
    return () => clearTimeout(t);
  }, [moving]);
  useEffect(() => () => setPreviewsPlaying(false), []);
  // ---- end video previews ----

  // ---- tile events: one set of handlers on the grid, not five per tile ----
  const byId = useMemo(() => new Map(props.items.map((x) => [x.id, x])), [props.items]);
  const itemOf = (target: EventTarget | null): Item | null => {
    const el = (target as Element | null)?.closest?.<HTMLElement>('[data-item]');
    if (!el || !ref.current?.contains(el)) return null;
    return byId.get(Number(el.dataset.item)) ?? null;
  };

  // One rule for clicks, arrow keys and everything else (selection.ts).
  const click = (e: React.MouseEvent, item: Item) => {
    const p = clickPick(props.items.map((x) => x.id), props.selected, props.anchor, item.id, { ctrl: e.ctrlKey || e.metaKey, shift: e.shiftKey });
    props.onSelect(p.selected, p.anchor, p.additive);
    props.onCursor?.(p.cursor);
  };

  // Dragging the selection onto any folder moves it there.
  const startDrag = (e: React.PointerEvent, item: Item) => {
    if (!props.onDropOnFolder) return;
    const ids = props.selected.has(item.id) ? [...props.selected] : [item.id];
    const n = `${ids.length} item${ids.length > 1 ? 's' : ''}`;
    // (Worked out once, when it is first over a folder: a click is the start of a drag too.)
    let homes: Set<string | null> | null = null;
    startMoveDrag(e, {
      label: (t) => (t ? `Move ${n} here` : n),
      // Not onto the folder they are all in already.
      canDrop: (t) => {
        homes ??= new Set(ids.map((id) => { const it = byId.get(id); return it ? `folder:${it.folderId ?? 'top'}` : null; }));
        return !(homes.size === 1 && homes.has(t));
      },
      onDrop: (t) => props.onDropOnFolder?.(ids, t),
    });
    props.onDragStart?.(e, ids);
  };

  const tileEvents = {
    onClick: (e: React.MouseEvent) => {
      const it = itemOf(e.target);
      if (it) click(e, it);
    },
    onDoubleClick: (e: React.MouseEvent) => {
      const it = itemOf(e.target);
      if (it) props.onOpen(it);
    },
    onKeyDown: (e: React.KeyboardEvent) => {
      if (e.key !== 'Enter') return;
      const it = itemOf(e.target);
      if (!it) return;
      // Opened here: the grid's own Enter below doesn't open it a second time.
      e.preventDefault();
      props.onOpen(it);
    },
    onPointerDown: (e: React.PointerEvent) => {
      const it = itemOf(e.target);
      if (it) startDrag(e, it);
    },
    onContextMenu: (e: React.MouseEvent) => {
      const it = itemOf(e.target);
      if (!it) return;
      e.preventDefault();
      props.onContext(e, it);
    },
    // pointerenter / pointerleave don't bubble; over / out do (out also fires moving between a tile's own parts).
    onPointerOver: (e: React.PointerEvent) => {
      const it = itemOf(e.target);
      if (it) setHover(it.id);
    },
    onPointerOut: (e: React.PointerEvent) => {
      const el = (e.target as Element).closest?.('[data-item]');
      if (!el || (e.relatedTarget instanceof Node && el.contains(e.relatedTarget))) return;
      const id = Number((el as HTMLElement).dataset.item);
      setHover((h) => (h === id ? null : h));
    },
  };

  // The hovered video/GIF uncropped: same scale as in its tile, the tile
  // just grows in the direction that was cut off. Kept inside the view.
  // The picture you hover a moment, or move the cursor to, starts decoding at screen size:
  // opening it is then instant (picturecache.ts keeps it).
  const warmId = hover ?? props.cursor ?? null;
  useEffect(() => {
    if (warmId == null) return;
    const it = props.items.find((x) => x.id === warmId);
    if (!it || (it.kind !== 'image' && it.kind !== 'gif')) return;
    const t = setTimeout(() => preloadHovered({ src: mediaUrl(it.id), kind: it.kind, size: it.width && it.height ? { w: it.width, h: it.height } : null }), 250);
    return () => clearTimeout(t);
  }, [warmId]); // eslint-disable-line react-hooks/exhaustive-deps
  const hoverIdx = hover != null ? props.items.findIndex((x) => x.id === hover) : -1;
  const hovered = hoverIdx >= 0 ? props.items[hoverIdx] : null;
  let pop: { left: number; top: number; w: number; h: number; item: Item } | null = null;
  if (props.wholeOnHover && mode === 'grid' && hovered && rested === hover && live(hovered, props.preview, hover) && hovered.width && hovered.height) {
    const b = layout.boxes[hoverIdx];
    const s = Math.max(b.w / hovered.width, b.h / hovered.height);
    const w = hovered.width * s;
    const h = hovered.height * s;
    if (w > b.w + 2 || h > b.h + 2) {
      let left = b.x + (b.w - w) / 2;
      let top = b.y + (b.h - h) / 2;
      left = Math.max(0, Math.min(width - w, left));
      const at = viewNow.current;
      const vTop = Math.max(0, at.top + 4);
      top = Math.max(vTop, Math.min(at.bottom - 4 - h, top));
      pop = { left, top, w, h, item: hovered };
    }
  }

  const showMini = !!props.minimap && wantsMinimap(layout.height, view.bottom - view.top);
  const labelNow = (i: number) => {
    const gs = props.groups;
    if (gs?.length) {
      let label: string | null = null;
      for (const g of gs) if (g.start <= i) label = g.label;
      return label;
    }
    return props.items[i] ? props.minimapLabel?.(props.items[i]) ?? null : null;
  };
  const label = useRef(labelNow);
  label.current = labelNow;
  const labelAt = useCallback((i: number) => label.current(i), []);

  let loading = false;
  useLayoutEffect(() => {
    waiting.current = loading;
    popUp.current = !!pop;
  });
  return (
    <div ref={ref} className={`mgrid${mode === 'shape' ? ' shape' : ''}`} style={{ height: layout.height, width: showMini ? `calc(100% - ${MINIMAP_RESERVE}px)` : undefined }} role="grid" aria-label="Media"
      {...tileEvents}>
      <AltEnlarge root={ref} items={props.items} />
      {showMini && <Minimap items={props.items} layout={layout} gridW={width} scroller={props.scroller} grid={ref} labelAt={labelAt} />}
      {layout.headers.filter((h) => headerDrawn(h, view)).map((h) => (
        <div key={h.y} className="group-head" style={{ top: h.y, height: HEADER_H }}>
          <b>{h.label}</b> <span className="faint">{count(h.count)}</span>
        </div>
      ))}
      {props.items.slice(from, to).map((it, k) => {
        const i = from + k;
        const b = layout.boxes[i];
        const ver = readyVersion(it);
        // Its thumbnail's address (a new address is a new QueuedThumb).
        const url = tileThumbUrl(it, b.w, b.h, ver);
        // Shown (or failed) already: no turn to wait for, and nothing about the scroll concerns it.
        const shown = thumbCache.has(url) || loaded.current.has(url);
        const prio = shown ? 0 : tilePriority(b.y, b.y + b.h, view.top, view.bottom, view.dir);
        if (!shown && it.thumb === 'ok') loading = true;
        const faces = props.faceBoxes || props.faceCrop ? props.faces?.get(it.id) : undefined;
        return (
          <Tile key={it.id} it={it} x={b.x} y={b.y} w={b.w} h={b.h} mode={mode} store={selStore}
            flinging={!shown && view.fling} prio={prio}
            dimmed={!!props.dimmed?.has(it.id)} hoverInfo={!!props.hoverInfo} pointedAt={!!props.hoverInfo && hover === it.id}
            layer={pop?.item.id === it.id ? null : layers.get(it.id) ?? null}
            hasStrip={hasStrip(it)} hasTiny={hasTiny(it)} clip={clipVersion(it.id)} onCantPlay={cantPlay}
            faces={faces} faceBoxes={!!props.faceBoxes} faceCrop={!!props.faceCrop}
            faceNames={props.faceBoxes && faces?.length ? faces.map((f) => (f.person != null ? props.personName?.(f.person) ?? '' : '')).join('\u0001') : ''}
            watched={watchedShare(it.kind, it.durationMs, resumeOf(it))} />
        );
      })}
      {pop && (
        <div className="whole-pop" style={{ left: pop.left, top: pop.top, width: pop.w, height: pop.h }} aria-hidden="true">
          <img src={itemThumbUrl(pop.item)} alt="" draggable={false} />
          <VideoPreview key={pop.item.id} id={pop.item.id} eager layer={quality === 'tiny' && hasTiny(pop.item) ? 'tiny' : pop.item.kind !== 'gif' ? 'real' : paused ? 'thumb' : 'gif'}
            hasStrip={hasStrip(pop.item)} hasTiny={hasTiny(pop.item)} clip={clipVersion(pop.item.id)} durationMs={pop.item.durationMs}
            w={pop.w} h={pop.h} aspect={pop.w / pop.h} fit="contain" />
        </div>
      )}
    </div>
  );
});

/** Where the picture sits inside a cropped tile: object-position (0–1) and its drawn size. */
function placement(it: Item, w: number, h: number, mode: 'grid' | 'shape', fs: FaceBox[] | undefined, faceCrop: boolean) {
  if (!it.width || !it.height) return null;
  const s0 = mode === 'shape' ? Math.min(w / it.width, h / it.height) : Math.max(w / it.width, h / it.height);
  const dw = it.width * s0;
  const dh = it.height * s0;
  let px = 0.5;
  let py = 0.5;
  if (faceCrop && mode !== 'shape' && fs?.length) {
    // Centre the biggest face (as far as the crop allows).
    const f = fs.reduce((a, b) => (b.w * b.h > a.w * a.h ? b : a));
    const cx = f.x + f.w / 2;
    const cy = f.y + f.h / 2;
    const ox = Math.min(0, Math.max(w - dw, w / 2 - cx * dw));
    const oy = Math.min(0, Math.max(h - dh, h / 2 - cy * dh));
    px = dw > w ? ox / (w - dw) : 0.5;
    py = dh > h ? oy / (h - dh) : 0.5;
  }
  return { px, py, dw, dh, ox: (w - dw) * px, oy: (h - dh) * py };
}

/**
 * One grid tile. Memoised, with only plain values (and stable objects) as
 * props, so scrolling, hovering and selecting redraw just the tiles they
 * change; clicks etc. are handled once on the grid (tileEvents).
 */
/** A tile's thumbnail version: undefined while its thumbnail never changed since the grid loaded. */
function readyVersion(it: Item): number | undefined {
  if (it.thumb === 'ok') return undefined;
  return thumbVersion(it.id) || undefined;
}

const Tile = memo(function Tile(p: {
  it: Item;
  x: number;
  y: number;
  w: number;
  h: number;
  mode: 'grid' | 'shape';
  store: MemberStore;
  /** Scrolling fast: thumbnails off screen wait their turn a little longer. */
  flinging: boolean;
  prio: number;
  dimmed: boolean;
  /** Name and size show when the mouse is on it… */
  hoverInfo: boolean;
  /** …as it is now. */
  pointedAt: boolean;
  /** What plays on it (null: nothing). */
  layer: Layer | null;
  hasStrip: boolean;
  hasTiny: boolean;
  /** Which preview clip (previews.ts clipVersion). */
  clip: number;
  onCantPlay: (id: number) => void;
  faces: FaceBox[] | undefined;
  faceBoxes: boolean;
  faceCrop: boolean;
  /** The face boxes' names, joined by U+0001 (a plain string keeps the memo working). */
  faceNames: string;
  watched: number | null;
}) {
  const { it, w, h, mode, watched } = p;
  const b = { w, h };
  const sel = useMember(p.store, it.id);
  // Made while the grid shows (a tile that had none yet). A tile already showing one
  // keeps it (a quietly sharpened copy shows next time: no flash under your eyes).
  useThumbVersion(it.thumb === 'ok' ? null : it.id);
  const ready = readyVersion(it);
  const hasThumb = it.thumb === 'ok' || ready !== undefined;
  const place = p.faces ? placement(it, w, h, mode, p.faces, p.faceCrop) : null;
  const names = p.faceNames.split('\u0001');
  // An original the window can't show itself (HEIC, MOV…): a calm placeholder, not "Can't play".
  const phone = isPhoneOriginal(it);
  return (
    <button type="button" role="gridcell" aria-selected={sel} title={it.note ? `${it.name}\n${it.note}` : it.name} data-item={it.id}
      className={`tile${sel ? ' sel' : ''}${it.kind === 'pdf' || it.kind === 'text' ? ' doc' : ''}${p.dimmed ? ' cut' : ''}${p.hoverInfo ? ' hinfo' : ''}`}
      style={{ left: p.x, top: p.y, width: w, height: h, ...sketchStyle(it, place && p.faceCrop ? place : null) }}>
      {storedOnly(it.kind) ? (
        <StoredTileFace it={it} w={w} />
      ) : phone ? (
        <span className="tile-msg phone-orig">
          <span className="phone-orig-type">{typeBadge(it)}</span>
          {w >= 110 && <span className="phone-orig-text">Original · open its copy to view</span>}
        </span>
      ) : hasThumb && it.thumb !== 'failed' ? (
        <QueuedThumb key={tileThumbUrl(it, w, h, ready)} url={tileThumbUrl(it, w, h, ready)} prio={p.prio} flinging={p.flinging}
          style={place && p.faceCrop ? { objectPosition: `${place.px * 100}% ${place.py * 100}%` } : undefined} />
      ) : it.thumb === 'failed' ? (
        <span className="tile-msg"><BrokenIcon /> Can't play</span>
      ) : (
        <span className="tile-msg"><span className="spinner small" /></span>
      )}
      {p.layer && (
        <VideoPreview id={it.id} layer={p.layer} hasStrip={p.hasStrip} hasTiny={p.hasTiny} clip={p.clip} onCantPlay={p.onCantPlay} durationMs={it.durationMs}
          w={b.w} h={b.h} aspect={it.width && it.height ? it.width / it.height : b.w / b.h} fit={mode === 'shape' ? 'contain' : 'cover'} />
      )}
      {p.faceBoxes && place && (it.kind === 'image' || it.kind === 'gif') && p.faces?.map((f, fi) => {
        const known = f.person != null;
        const name = known ? names[fi] || undefined : undefined;
        const small = b.w < 120;
        const left = place.ox + f.x * place.dw;
        const top = place.oy + f.y * place.dh;
        return (
          <span key={f.id} className={`tile-face${known ? '' : ' unknown'}${small ? ' small' : ''}`} aria-hidden="true"
            style={{ left, top, width: f.w * place.dw, height: f.h * place.dh }}>
            {(known ? name : !small) && <span className="tile-face-tag">{known ? name : '?'}</span>}
          </span>
        );
      })}
      {p.pointedAt && (
        <span className="tile-info" aria-hidden="true">
          <span className="ellipsis">{it.name}</span>
          <span className="faint">{[it.width && it.height ? `${it.width}×${it.height}` : '', formatBytes(it.size)].filter(Boolean).join(' · ')}</span>
        </span>
      )}
      {it.linked && <span className="linked" title={it.copyOf != null ? 'A copy that takes no space (it shares the original’s stored file)' : 'Has copies that take no space'}>⧉</span>}
      {sel && <span className="tick" aria-hidden="true">✓</span>}
      {it.favourite && <span className="fav" aria-label="Favourite"><HeartIcon filled size={15} /></span>}
      {shownWeight(it.weight) !== 1 && <span className="wt" title={ComesUp(it.weight)}>×{shownWeight(it.weight)}</span>}
      {it.kind === 'video' && !phone && <span className="badge">{formatTime(it.durationMs) || 'VIDEO'}</span>}
      {watched != null && <span className="tile-progress" title={`Watched ${Math.round(watched * 100)}%`}><span style={{ width: `${watched * 100}%` }} /></span>}
      {it.kind === 'gif' && <span className="badge">GIF</span>}
      {it.kind === 'pdf' && <span className="badge">PDF</span>}
      {it.kind === 'text' && <span className="badge">{it.ext.toUpperCase()}</span>}
      {it.kind === 'audio' && <span className="badge">{formatTime(it.durationMs) || it.ext.toUpperCase() || 'MUSIC'}</span>}
    </button>
  );
});

// ---- instant colour sketches and queued thumbnails (sketch.ts, loadqueue.ts) -------------

/** The tile's background until its thumbnail is in: the item's colour sketch, softly stretched. */
function sketchStyle(it: Item, place: { px: number; py: number } | null): React.CSSProperties | undefined {
  const url = it.thumb === 'ok' ? sketchUrl(it.sketch) : null;
  if (!url) return undefined;
  return {
    backgroundImage: `url("${url}")`,
    backgroundSize: 'cover',
    backgroundPosition: place ? `${place.px * 100}% ${place.py * 100}%` : 'center',
  };
}

/** Tiles off screen wait this long (ms, while the scroll stays put) before they ask for their thumbnail. */
const PREFETCH_WAIT_MS = 90;

/**
 * A tile's thumbnail address: the small (256 px) one when that is sharp
 * enough for the tile at this screen's pixel density, else the big one;
 * versioned by the stored thumbnail (and by `remade`, a count of remakes
 * seen while this grid shows), so a new thumbnail is a new address.
 */
function tileThumbUrl(it: Item, w: number, h: number, remade: number | undefined): string {
  const v = `${it.thumbV ?? ''}${remade ? `.${remade}` : ''}`;
  return thumbUrl(it.id, v, smallEnough(w, h, it.width, it.height));
}

/**
 * A grid thumbnail that waits for its turn (loadqueue.ts: on screen first,
 * then where the scroll is heading), then fades in over the sketch. Fetched
 * by hand (cancellable: a tile scrolled away stops its load, and a tile far
 * off screen gives its place to one on screen) and kept in memory
 * (thumbcache.ts), so it shows at once when it comes back.
 */
function QueuedThumb(props: { url: string; prio: number; flinging?: boolean; style?: React.CSSProperties }) {
  const { url, prio } = props;
  // Fetched before (this grid or another): straight away, no fade.
  const [first] = useState(() => thumbCache.peek(url));
  const [src, setSrc] = useState<string | null>(first);
  /** This tile counts as a user of the kept copy (so it isn't let go while shown). */
  const held = useRef(false);
  const alive = useRef(true);
  useEffect(() => {
    if (src) return;
    const ask = () => thumbQueue.want(url, prio, (signal) => {
      thumbCache.load(url, signal, prio < ON_SCREEN ? 'high' : 'low').then(
        (blobUrl) => {
          thumbQueue.done(url);
          if (!alive.current) {
            thumbCache.release(url);
            return;
          }
          held.current = true;
          setSrc(blobUrl);
        },
        () => {
          // Cancelled: it is asked for again when its turn comes back (or the tile is gone).
          if (signal.aborted) return;
          thumbQueue.done(url);
          // Couldn't fetch it by hand: let the picture load it itself.
          if (alive.current) setSrc(url);
        },
      );
    });
    // On screen, or already in line (a new priority): now. Other tiles join the
    // line only once the scroll lets them stay a moment (while flinging, tiles
    // on screen too), so a fling doesn't start, and then cancel, loads for
    // every row it flies past.
    if ((prio < ON_SCREEN && !props.flinging) || thumbQueue.has(url)) {
      ask();
      return;
    }
    const t = setTimeout(ask, PREFETCH_WAIT_MS);
    return () => clearTimeout(t);
  }, [url, prio, src, props.flinging]);
  // (A new address is a new component: the caller keys it by address.)
  useEffect(() => {
    alive.current = true;
    if (src && !held.current) {
      // Shown from memory: hold on to it (or, if it was let go meanwhile, load it again).
      if (thumbCache.take(url)) held.current = true;
      else setSrc(null);
    }
    return () => {
      alive.current = false;
      thumbQueue.drop(url);
      if (held.current) thumbCache.release(url);
      held.current = false;
    };
  }, [url]); // eslint-disable-line react-hooks/exhaustive-deps
  if (!src) return null;
  return (
    <img className={first ? 'thumb in' : 'thumb'} src={src} alt="" draggable={false} style={props.style} decoding="async"
      fetchPriority={prio < ON_SCREEN ? 'high' : 'low'}
      ref={(el) => {
        if (el?.complete && el.naturalWidth > 0) el.classList.add('in');
      }}
      onLoad={(e) => e.currentTarget.classList.add('in')} />
  );
}

