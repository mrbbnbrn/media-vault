// Multi-screen: several players at once, each with its own source, order,
// repeat, speed and sound. Layouts: 1–8 panels in a grid, shaped layouts
// (circles, diamonds, bubbles… every area is a panel), and a wall of many
// small tiles that swap at random. Double-click a panel to watch it alone;
// the others pause and continue where they were when you come back.
// Also the "Open player" screen, which plays files and folders dropped from
// Windows without any vault.

import { getSwitch, setSwitch } from '../switches';
import { errText } from '../text';
import { ErrorBoundary } from '../components/ErrorBoundary';
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { open } from '@tauri-apps/plugin-dialog';
import { onlyShown } from '../kinds';
import { isPhoneOriginal } from '../phoneoriginal';
import { useShowing, useWatching } from '../showing';
import { api, inTauri, onLocked, type FolderCard, type Item, type Named, type TagCount } from '../api';
import type { Nav } from '../App';
import { ContextMenu, Dropdown, Modal, PromptDialog, type MenuItem } from '../components/Dialogs';
import { FolderPicker } from '../components/FolderPicker';
import {
  CloseIcon, FullscreenIcon, GridIcon, HeartIcon, ImportIcon, LoopIcon, MuteIcon, NextIcon, PauseIcon, PlayIcon, PrevIcon, SoundIcon,
} from '../components/Icons';
import { lookMenuItems } from '../components/MediaLooks';
import { Player, type PlayerHandle } from '../components/Player';
import { Wall, WALL_SIZES, WALL_SPEEDS } from '../components/Wall';
import { MosaicWall } from '../components/MosaicWall';
import { BreatheControls, BreatheShow } from '../components/BreatheShow';
import { DEFAULT_BREATHE, normalizeBreathe, type BreatheSettings } from '../breathe';
import { GridModeBar, GridModeButtons, GridModeStage, GRID_MODE_INFO } from '../components/GridModes';
import { DEFAULT_GRID_MODES, isGridMode, normalizeGridModes, type GridModes } from '../gridmodes';
import { DEFAULT_MOSAIC, MOSAIC_SIZES, MOSAIC_SPEEDS, normalizeMosaic, type MosaicSettings } from '../mosaic';
import { setDropHandler } from '../drop';
import { setCleanFullscreen } from '../fullscreen';
import { fromItem, fromLocal, type PlayItem } from '../media';
import { DEFAULT_PLAYBACK, normalize, type PlaybackSettings } from '../presets';
import { rememberSound, unmuteVolume, withSound } from '../prefs';
import { sorted } from '../playlist';
import { freeSpot } from '../spots';
import { buildShapes, type ShapePanel, GRID_LAYOUTS, layoutDef, MAX_PANELS, SHAPE_GROUPS, SHAPE_LAYOUTS } from '../shapes';
import { fitRectInShape } from '../shapefit';
import { SettingsMenu } from './Viewer';
import { useLayer } from '../keylayers';
import { say } from '../messages';
import { favouriteWithUndo, weightWithUndo } from '../vieweractions';
import { isRedoKey, pushUndo, redoLast, redoText, undoLast } from '../undo';
import { freeEntry, freeSnapshot, restoreFree, setFreeLayouts, type FreeSnapshot } from '../customLayouts';
import { onVaultClosed } from '../vaultclosed';
import { hasSource, keepSetup, lastSetup, rememberSetup, sourceOf } from '../multiscreenmemory';
import type { LibView } from './Library';
import { LayoutEditor, MyLayoutsMenu, useFreeLayouts, type EditTarget } from '../components/LayoutEditor';

export type Source =
  | { t: 'folder'; id: number; name: string; recursive: boolean }
  | { t: 'tags'; tags: string[] }
  | { t: 'favourites' }
  | { t: 'all' }
  | { t: 'local'; paths: string[]; title: string };

interface Panel {
  id: number;
  source: Source | null;
  settings: PlaybackSettings;
  items: PlayItem[];
  startKey?: string;
  error?: string;
  /** Bumps whenever something is chosen for this panel (a panel that ran into a problem starts afresh then). */
  chosen?: number;
}

interface WallState {
  source: Source | null;
  items: PlayItem[];
  count: number;
  speed: 'calm' | 'normal' | 'fast';
  /** Colour flow: tiles sit next to ones of similar colour (older saves do not have it). */
  colour?: boolean;
  error?: string;
}

export interface LayoutSettings {
  /** Older saved layouts only have the panel count. */
  n?: number;
  layout?: string;
  master: number;
  /** `at`: the item it was at (only the last set-up keeps it, not a layout saved by name). */
  panels: { source: Source | null; settings: PlaybackSettings; at?: string }[];
  wall?: { source: Source | null; count: number; speed: WallState['speed']; colour?: boolean };
  /** Mosaic mode (shares the wall's source). Older saves do not have it. */
  mosaic?: MosaicSettings;
  /** Breathe mode (shares the wall's source). Older saves do not have it. */
  breathe?: BreatheSettings;
  /** Breathing grid, Pulse grid and Parallax layers (share the wall's source). Older saves do not have them. */
  grids?: GridModes;
  /** The free-form layout's boxes, when it uses one. */
  free?: FreeSnapshot;
}

function sourceLabel(s: Source | null): string {
  if (!s) return 'Empty';
  switch (s.t) {
    case 'folder': return s.name + (s.recursive ? '' : ' (this folder only)');
    case 'tags': return `Tag: ${s.tags.join(' + ')}`;
    case 'favourites': return 'Favourites';
    case 'all': return 'Everything';
    case 'local': return s.title;
  }
}

/** What plays in the windows: never music and other files (kinds.ts), nor originals the window can't show (HEIC, MOV…: their viewable copy is there too). */
const playable = (list: Item[]): PlayItem[] => onlyShown(list).filter((i) => !isPhoneOriginal(i)).map(fromItem);

async function resolve(s: Source): Promise<{ items: PlayItem[]; startKey?: string; title?: string }> {
  switch (s.t) {
    case 'folder': return { items: playable(await api.queryItems({ folder: s.id, recursive: s.recursive })) };
    case 'tags': return { items: playable(await api.queryItems({ tags: s.tags })) };
    case 'favourites': return { items: playable(await api.queryItems({ favouritesOnly: true })) };
    case 'all': return { items: playable(await api.queryItems({})) };
    case 'local': {
      const set = await api.scanLocal(s.paths);
      const items = set.items.map(fromLocal);
      return { items, startKey: items[set.start]?.key, title: set.title };
    }
  }
}

// ---- fit, "Repeat this one" and "Apply to every window…" (begin) ----
/** For Fit: a tilted panel's shape as seen by its turned media. */
function turnedShape(sp: ShapePanel): Pick<ShapePanel, 'box' | 'd' | 'outline'> {
  if (!sp.turn) return sp;
  return { box: { x: 0, y: 0, w: sp.turn.w, h: sp.turn.h }, d: '', outline: { kind: 'poly', pts: sp.turn.outline } };
}

const FIT_NAMES = { contain: 'Fit', cover: 'Fill', original: 'Original' } as const;

/** What "Apply to every window…" can copy, and the settings each part covers. */
type ApplyPart = 'playback' | 'sound' | 'fit' | 'source';
const APPLY_PARTS: { id: ApplyPart; label: string }[] = [
  { id: 'playback', label: 'Playback (speed, sort, repeat, timing, transitions)' },
  { id: 'sound', label: 'Sound (volume, mute)' },
  { id: 'fit', label: 'Fit and looks (mirror world, echo trail)' },
  { id: 'source', label: 'What it shows (source)' },
];
const PART_KEYS: Record<Exclude<ApplyPart, 'source'>, (keyof PlaybackSettings)[]> = {
  playback: ['imageSeconds', 'videoMaxSeconds', 'videoRandomStart', 'gifLoops', 'gifMaxSeconds', 'order', 'repeat', 'repeatThis', 'speed',
    'transition', 'fadeMs', 'beatSync', 'beatEvery', 'beatMinSeconds', 'kenBurns',
    'beatMontage', 'beatDrop', 'speedRamp'],
  sound: ['volume', 'muted'],
  fit: ['fit', 'blurBg', 'mirror', 'echo'],
};
const APPLY_KEY = 'multiscreen.applyToAll';
function lastApplyParts(): ApplyPart[] {
  try {
    const v = JSON.parse(getSwitch(APPLY_KEY) ?? 'null');
    if (Array.isArray(v)) return v.filter((x): x is ApplyPart => APPLY_PARTS.some((p) => p.id === x));
  } catch { /* not available */ }
  return ['playback', 'sound', 'fit'];
}
function rememberApplyParts(parts: ApplyPart[]) {
  try {
    setSwitch(APPLY_KEY, JSON.stringify(parts));
  } catch { /* not available */ }
}
/** The chosen parts of `from`'s settings, to lay over another panel's. */
function pickSettings(from: PlaybackSettings, parts: ApplyPart[]): Partial<PlaybackSettings> {
  const out: Partial<PlaybackSettings> = {};
  for (const part of parts) {
    if (part === 'source') continue;
    for (const k of PART_KEYS[part]) (out as Record<string, unknown>)[k] = from[k];
  }
  return out;
}
// ---- fit, "Repeat this one" and "Apply to every window…" (end) ----

let nextId = 1;
/** A new panel plays shuffled (panels with the same folder would show the same things at once); files opened without a vault play in order. */
const blank = (vault: boolean, settings?: PlaybackSettings): Panel => ({
  id: nextId++, source: null, items: [],
  settings: settings ?? { ...withSound(DEFAULT_PLAYBACK), ...(vault ? { order: 'shuffle' as const } : {}) },
});
const sameSource = (a: Source | null, b: Source | null) => !!a && !!b && JSON.stringify(a) === JSON.stringify(b);
const blankWall = (): WallState => ({ source: null, items: [], count: 20, speed: 'normal' });

/**
 * Panels survive leaving and coming back while this vault is open, with their items (the set-up without
 * them is kept in the vault: multiscreenmemory.ts). They name folders and hold items by their number, so
 * they go when it locks and never show in another vault.
 */
let remembered: { vault: string; layout: string; panels: Panel[]; master: number; wall: WallState } | null = null;
onVaultClosed(() => {
  remembered = null;
});
let rememberedMosaic: MosaicSettings = DEFAULT_MOSAIC;
let rememberedBreathe: BreatheSettings = DEFAULT_BREATHE;
let rememberedGrids: GridModes = DEFAULT_GRID_MODES;
void onLocked(() => {
  remembered = null;
  setFreeLayouts([]);
}).catch(() => {});

/** Where the panels are is kept this often while they play (ms). */
const SPOTS_MS = 60_000;

/** One of the layouts that show everything from one source (the wall and its kind). */
const isWallLayout = (id: string) => id === 'wall' || id === 'mosaic' || id === 'breathe' || isGridMode(id);

/** Small picture of a layout for the layout menu. */
function LayoutThumb({ id }: { id: string }) {
  const W = 96;
  const H = 54;
  const shapes = useMemo(() => buildShapes(id, W, H), [id]);
  return (
    <svg width={W} height={H} viewBox={`0 0 ${W} ${H}`} aria-hidden="true" className="lthumb">
      <rect width={W} height={H} rx="3" fill="#0b0c0e" />
      {[...shapes].map((p, i) => ({ p, i })).sort((a, b) => a.p.z - b.p.z).map(({ p, i }) => (
        <path key={i} d={p.d} transform={`translate(${p.box.x} ${p.box.y})`} fill={i === 0 ? 'var(--accent)' : i % 2 ? '#2d6f69' : '#22514d'}
          stroke="#0b0c0e" strokeWidth="1.4" strokeLinejoin="round" />
      ))}
    </svg>
  );
}

/** `from`: the page of the library it was opened from. */
export function MultiScreen({ nav, onBack, vault, from, onShowFolder }: { nav: Nav; onBack: () => void; vault: boolean; from?: LibView;
  /** Leave for this folder of the library (null: not in one), with this item shown. */
  onShowFolder?: (folder: number | null, item: number) => void }) {
  const vaultPath = nav.app.session?.path ?? '';
  const [was] = useState(() => (remembered?.vault === vaultPath ? remembered : null));
  const [layout, setLayout] = useState(was?.layout ?? (vault ? '4' : '1'));
  const [panels, setPanels] = useState<Panel[]>(() => {
    const p = was?.panels ?? [];
    return [...p, ...Array.from({ length: Math.max(0, MAX_PANELS - p.length) }, () => blank(vault))];
  });
  const [wall, setWall] = useState<WallState>(was?.wall ?? blankWall());
  const [mosaic, setMosaicState] = useState<MosaicSettings>(rememberedMosaic);
  const setMosaic = (patch: Partial<MosaicSettings>) => setMosaicState((m) => (rememberedMosaic = { ...m, ...patch }));
  const [breathe, setBreatheState] = useState<BreatheSettings>(rememberedBreathe);
  const setBreathe = (patch: Partial<BreatheSettings>) => setBreatheState((b) => (rememberedBreathe = { ...b, ...patch }));
  const [grids, setGridsState] = useState<GridModes>(rememberedGrids);
  const setGrids = (patch: Partial<GridModes>) => setGridsState((g) => (rememberedGrids = { ...g, ...patch }));
  const [master, setMaster] = useState(was?.master ?? 0.8);
  const [masterMuted, setMasterMuted] = useState(false);
  const [allPaused, setAllPaused] = useState(false);
  const [focus, setFocus] = useState(0);
  const [clean, setClean] = useState(false);
  const [mouse, setMouse] = useState(true);
  const [picking, setPicking] = useState<{ panel: number | 'wall'; kind: 'folder' | 'tags' } | null>(null);
  const [folders, setFolders] = useState<FolderCard[]>([]);
  const [tags, setTags] = useState<TagCount[]>([]);
  const [layouts, setLayouts] = useState<Named<LayoutSettings>[]>([]);
  /** What the library showed before (offered first in "Choose what to play"). */
  const [cameFrom, setCameFrom] = useState<Source | null>(null);
  /** The last set-up is in (only then may changes replace it). */
  const [restored, setRestored] = useState(!!was);
  const [saving, setSaving] = useState(false);
  const [shapeMenu, setShapeMenu] = useState(false);
  const [editing, setEditing] = useState<EditTarget | null>(null);
  const free = useFreeLayouts(vault, layout, (id) => changeLayout(id));
  const [solo, setSolo] = useState<number | null>(null);
  const [wallSolo, setWallSolo] = useState<PlayItem | null>(null);
  const [hover, setHover] = useState<number | null>(null);
  const [applyFrom, setApplyFrom] = useState<number | null>(null);
  const [, bump] = useState(0);
  const [stage, setStage] = useState({ w: 1280, h: 720 });
  const handles = useRef<(PlayerHandle | null)[]>([]);
  const mouseTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const hoverTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const soloResume = useRef<number[]>([]);
  const stageRef = useRef<HTMLDivElement>(null);

  // Mosaic is a kind of wall: same source, same "watch it alone".
  const isMosaic = layout === 'mosaic';
  const isBreathe = layout === 'breathe';
  const gridMode = isGridMode(layout) ? layout : null;
  const isWall = layout === 'wall' || isMosaic || isBreathe || !!gridMode;
  const def = layoutDef(isWall ? '4' : layout);
  const n = isWall ? 0 : def.count;
  const countRef = useRef(n);
  countRef.current = n;

  /** Chosen by hand since it opened (counts until the last set-up is back). */
  const early = useRef<{ layout?: string; all?: boolean }>({});
  /** Deleted while watching one wall tile alone: they leave the wall when it shows again (the player there keeps its place meanwhile). */
  const wallGone = useRef(new Set<string>());
  /** The vault has closed (this screen goes in a moment): nothing is remembered from now on, not even what was still loading. */
  const shut = useRef(false);
  useEffect(() => onVaultClosed(() => {
    shut.current = true;
  }), []);
  useEffect(() => {
    if (vault && shut.current) return;
    if (restored || !vault) remembered = { vault: vaultPath, layout, panels, master, wall };
  }, [restored, layout, panels, master, wall]); // eslint-disable-line react-hooks/exhaustive-deps
  /** Where each panel is now (by its id). */
  const at = useRef(new Map<number, string>());
  /** The item a panel is at, or will start with (null: not known yet). */
  const spotOf = (p: Panel): string | null => {
    const key = at.current.get(p.id);
    if (key && p.items.some((x) => x.key === key)) return key;
    return p.startKey ?? (p.settings.order === 'shuffle' || p.settings.order === 'random' || p.settings.order === 'weighted' ? null : sorted(p.items, p.settings.order)[0]?.key ?? null);
  };
  /** A start of its own for a panel, away from the other windows with the same things. */
  const ownSpot = (p: Panel, items: PlayItem[], others: Panel[]): string | undefined => {
    const taken = others.map(spotOf).filter((k): k is string => k != null);
    return taken.length ? freeSpot(items, p.settings.order, taken) : undefined;
  };
  // Left while one tile of a wall was on its own: what was deleted there isn't in the remembered wall.
  // The panels carry on where they were.
  useEffect(() => () => {
    if (remembered) remembered.panels = remembered.panels.map((p) => ({ ...p, startKey: spotOf(p) ?? undefined }));
    const gone = wallGone.current;
    if (remembered && gone.size) remembered.wall = { ...remembered.wall, items: remembered.wall.items.filter((x) => !gone.has(x.key)) };
  }, []);

  useEffect(() => {
    if (!vault) return;
    let live = true;
    void (async () => {
      const list = await api.folders();
      if (!live) return;
      setFolders(list);
      const start = sourceOf(from, list);
      setCameFrom(start);
      if (!was) {
        // First time since the vault was opened: as it was last time, else with what you came from.
        const kept = await lastSetup(list);
        if (!live) return;
        // What you chose while that was read stays: a layout, what a panel plays, or a whole saved layout.
        const { layout: mine, all } = early.current;
        const picks = new Map(asked.current);
        const last = all ? null : kept;
        if (last) {
          const filling = loadLayout({ id: null, name: 'last', settings: last }, false);
          for (const [at, source] of picks) void assign(at, source);
          if (mine) changeLayout(mine);
          await filling;
        }
        if (start && !all && !picks.size && !(last && hasSource(last))) await assign(last && isWallLayout(last.layout ?? '') ? 'wall' : 0, start);
      }
      if (live) setRestored(true);
    })().catch(() => {}); // (couldn't be read: what is kept stays as it is)
    return () => {
      live = false;
    };
  }, [vault]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    if (!vault) return;
    api.allTags().then(setTags).catch(() => {});
    api.listNamed<LayoutSettings>('layout').then(setLayouts).catch(() => {});
  }, [vault]);

  useLayoutEffect(() => {
    const el = stageRef.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setStage({ w: el.clientWidth, h: el.clientHeight }));
    ro.observe(el);
    setStage({ w: el.clientWidth, h: el.clientHeight });
    return () => ro.disconnect();
  }, [isWall, def.kind, !!editing]);

  const update = (idx: number, patch: Partial<Panel>) => setPanels((ps) => ps.map((p, i) => (i === idx ? { ...p, ...patch } : p)));

  /** The newest choice per panel: an older one whose list comes later doesn't replace it. */
  const asked = useRef(new Map<number | 'wall', Source>());
  const assign = useCallback(async (idx: number | 'wall', source: Source, from?: string) => {
    asked.current.set(idx, source);
    const late = () => asked.current.get(idx) !== source;
    try {
      const r = await resolve(source);
      if (late()) return;
      const src = source.t === 'local' && r.title ? { ...source, title: r.title } : source;
      if (idx === 'wall') {
        const items = r.items.filter((i) => i.kind === 'image' || i.kind === 'gif' || i.kind === 'video');
        setWall((w) => ({ ...w, source: src, items, error: items.length ? undefined : 'No pictures, GIFs or videos there.' }));
        return;
      }
      setPanels((ps) => ps.map((p, i) => (i === idx ? { ...p, source: src, items: r.items,
        // Where it was last time; else its own spot when other windows show the same.
        startKey: r.startKey ?? (from && r.items.some((x) => x.key === from) ? from : ownSpot(p, r.items, ps.slice(0, countRef.current).filter((o, j) => j !== i && sameSource(o.source, src)))),
        chosen: (p.chosen ?? 0) + 1, error: r.items.length ? undefined : 'Nothing to play there.' } : p)));
    } catch (e) {
      if (late()) return;
      // (An empty one keeps what it should show: a drive that isn't there today may be back tomorrow.)
      if (idx === 'wall') setWall((w) => ({ ...w, source: w.source ?? source, error: errText(e) }));
      else setPanels((ps) => ps.map((p, i) => (i === idx ? { ...p, source: p.source ?? source, error: errText(e) } : p)));
    }
  }, []);

  // Files dropped from Windows play in the panel they land on (never imported).
  useEffect(() => {
    setDropHandler((paths, target) => {
      if (isWall) return void assign('wall', { t: 'local', paths, title: 'Dropped files' });
      let idx = target?.startsWith('player:') ? Number(target.slice(7)) : -1;
      if (idx < 0 || idx >= n) {
        const empty = panels.slice(0, n).findIndex((p) => !p.source);
        idx = empty >= 0 ? empty : focus;
      }
      assign(idx, { t: 'local', paths, title: 'Dropped files' });
    });
    return () => setDropHandler(null);
  });

  const toggleClean = useCallback(async () => {
    const next = !clean;
    setClean(next);
    await setCleanFullscreen(next);
  }, [clean]);
  useEffect(() => () => void setCleanFullscreen(false), []);

  const pauseAll = (p: boolean) => {
    setAllPaused(p);
    handles.current.slice(0, n).forEach((h) => h?.setPaused(p));
  };
  /** Space and the Pause button: every panel, or only the one you watch alone (the others wait anyway). */
  const alonePaused = solo != null ? !!handles.current[solo]?.isPaused() : null;
  const togglePause = () => {
    const h = solo != null ? handles.current[solo] : null;
    if (h) h.setPaused(!h.isPaused());
    else if (solo == null) pauseAll(!allPaused);
  };
  // A wall goes on by itself: it counts as playing (no locking while you watch), and background work slows down.
  const wallPlays = isWall && !editing && wall.items.length > 0 && !allPaused && !wallSolo;
  useWatching('wall', wallPlays);
  useShowing(wallPlays);

  // ---- solo: one panel full size, the others wait ---------------------------------------

  const enterSolo = (i: number) => {
    const resume: number[] = [];
    handles.current.slice(0, n).forEach((h, j) => {
      if (j !== i && h && !h.isPaused()) {
        resume.push(j);
        h.setPaused(true);
      }
    });
    soloResume.current = resume;
    setSolo(i);
    setFocus(i); // the keys act on the one you see
    setHover(null);
  };
  const exitSolo = () => {
    soloResume.current.forEach((j) => handles.current[j]?.setPaused(false));
    soloResume.current = [];
    setSolo(null);
  };
  const toggleSolo = (i: number) => (solo === i ? exitSolo() : solo == null ? enterSolo(i) : undefined);

  // ---- one tile of a wall on its own ----
  const closeWallSolo = () => {
    setWallSolo(null);
    const gone = wallGone.current;
    if (!gone.size) return;
    wallGone.current = new Set();
    setWall((w) => ({ ...w, items: w.items.filter((x) => !gone.has(x.key)) }));
  };

  // ---- favourites straight from a wall ----
  const pointer = useRef({ x: -1, y: -1 });
  /** The small heart on the tile just marked (or taken off again). */
  const [heart, setHeart] = useState<{ x: number; y: number; on: boolean; n: number } | null>(null);
  useEffect(() => {
    if (!heart) return;
    const t = setTimeout(() => setHeart(null), 1400);
    return () => clearTimeout(t);
  }, [heart]);
  const [tileMenu, setTileMenu] = useState<{ x: number; y: number; item: PlayItem } | null>(null);
  const tileOf = (el: Element | null | undefined) => el?.closest<HTMLElement>('[data-item]') ?? null;
  const itemOf = (el: HTMLElement | null) => (el ? wall.items.find((i) => i.key === el.dataset.item) : undefined);
  /** Marked here: looked at again after an undo. */
  const marked = useRef(new Map<number, PlayItem>());
  /** `on` left out: the other way round than it is now in the vault. */
  const favouriteTile = async (item: PlayItem | undefined, on?: boolean) => {
    if (!item || item.itemId == null || !vault) return void say(vault ? 'Point at a picture first, then F makes it a favourite' : 'Only things in the vault can be favourites');
    // (Where the tile is now: it may have gone by the time it is saved.)
    const el = [...(stageRef.current?.querySelectorAll<HTMLElement>('[data-item]') ?? [])].find((e) => e.dataset.item === item.key);
    const r = el?.getBoundingClientRect();
    const s = stageRef.current?.getBoundingClientRect();
    try {
      const to = on ?? !(await api.getItem(item.itemId)).favourite;
      await favouriteWithUndo(item, to);
      item.favourite = to;
      marked.current.set(item.itemId, item);
      if (r && s) setHeart((h) => ({ x: Math.max(6, r.left - s.left + 10), y: Math.max(6, r.top - s.top + 10), on: to, n: (h?.n ?? 0) + 1 }));
      say(`${to ? 'Added' : 'Removed'} “${item.name}” ${to ? 'to' : 'from'} favourites · Ctrl+Z undoes it`, 'done');
    } catch (e) {
      say(`Couldn't change the favourite: ${errText(e)}`, 'problem');
    }
  };
  const lookAtMarked = () => marked.current.forEach((item, id) => void api.getItem(id).then((now) => { item.favourite = now.favourite; }, () => {}));
  /** For the right-click menu of a wall tile. */
  const tileActs = (item: PlayItem): MenuItem[] => (item.itemId == null || !vault ? [] : [
    { label: item.favourite ? 'Remove from favourites' : 'Add to favourites', hint: 'F', onSelect: () => void favouriteTile(item, !item.favourite) },
    ...(onShowFolder ? [{ label: 'Show in folder', hint: 'leaves multi-screen', onSelect: () => onShowFolder(item.folderId, item.itemId!) }] : []),
  ]);

  /** Ctrl+Z: the last change (a favourite here, a deleted layout, or something in the library). */
  const undoHere = async () => {
    if (!vault) return;
    try {
      const label = await undoLast();
      if (!label) return void say('Nothing to undo');
      say(`Undone: ${label}`, 'done');
      handles.current.slice(0, n).forEach((h) => h?.undone());
      lookAtMarked();
    } catch (e) {
      say(`Couldn't undo: ${errText(e)}`, 'problem');
    }
  };

  /** Ctrl+Y: what was undone last, done again. */
  const redoHere = async () => {
    if (!vault) return;
    try {
      const r = await redoLast();
      say(redoText(r), r?.done ? 'done' : 'note');
      if (r?.done) handles.current.slice(0, n).forEach((h) => h?.undone());
      if (r?.done) lookAtMarked();
    } catch (e) {
      say(`Couldn't do it again: ${errText(e)}`, 'problem');
    }
  };

  const changeLayout = (id: string, byHand = true) => {
    if (byHand) early.current.layout = id;
    if (solo != null) exitSolo();
    closeWallSolo();
    setLayout(id);
    const d = isWallLayout(id) ? null : layoutDef(id);
    if (d) setFocus((f) => Math.min(f, d.count - 1));
  };

  // Keyboard: Space pause all, 1–9 choose a panel, ←/→, M and F (favourite; on a wall: the tile under the mouse) act on it, F11 clean full screen,
  // Ctrl+Z undo, Esc.
  // Backspace, Alt+← and the mouse's back button go back, like everywhere.
  const backNow = () => {
    if (wallSolo) closeWallSolo();
    else if (solo != null) exitSolo();
    else if (clean) toggleClean();
    else onBack();
  };
  const backRef = useRef(backNow);
  backRef.current = backNow;
  const layer = useLayer(true, { name: 'multi-screen', onBack: () => backRef.current() });
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.target as HTMLElement).closest('input, textarea, select, [role=dialog]')) return;
      if (wallSolo) return; // the player on top has the keyboard
      if (!layer.mine()) return; // a menu or dialog on top has it
      const k = e.key.toLowerCase();
      if ((e.ctrlKey || e.metaKey) && k === 'z' && !e.shiftKey) {
        e.preventDefault();
        if (!e.repeat) void undoHere();
        return;
      }
      if (isRedoKey(e)) {
        e.preventDefault();
        if (!e.repeat) void redoHere();
        return;
      }
      if (k === 'backspace' || (e.altKey && k === 'arrowleft')) {
        e.preventDefault();
        backNow();
        return;
      }
      if (k === ' ') { e.preventDefault(); togglePause(); }
      else if (solo == null && /^[1-9]$/.test(k) && Number(k) <= n) setFocus(Number(k) - 1);
      else if (k === 'arrowright') handles.current[focus]?.next();
      else if (k === 'arrowleft') handles.current[focus]?.prev();
      else if (k === 'm') handles.current[focus]?.toggleMute();
      else if (k === 'f' && !e.ctrlKey && !e.altKey && !e.metaKey) {
        if (e.repeat) return;
        if (!isWall) handles.current[focus]?.favourite();
        else if (wall.items.length) void favouriteTile(itemOf(tileOf(document.elementFromPoint(pointer.current.x, pointer.current.y))));
      } else if (k === 'f11') {
        e.preventDefault();
        if (!e.repeat) toggleClean();
      } else if (k === 'escape') {
        if (solo != null) exitSolo();
        else if (clean) toggleClean();
        else onBack();
      } else return;
      pokeMouse();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

  const pokeMouse = () => {
    setMouse(true);
    if (mouseTimer.current) clearTimeout(mouseTimer.current);
    mouseTimer.current = setTimeout(() => setMouse(false), 2500);
  };

  const controlsOnMouse = nav.app.config.fullscreenControlsOnMouse;
  const showBar = !clean || (controlsOnMouse && mouse);

  // ---- saved layouts ---------------------------------------------------------------------

  const setupNow = (withSpots = false): LayoutSettings => ({
    n: isWall ? 4 : n,
    layout,
    master,
    panels: panels.slice(0, Math.max(n, 1)).map((p) => ({ source: p.source, settings: p.settings, ...(withSpots && p.source ? { at: spotOf(p) ?? undefined } : {}) })),
    wall: { source: wall.source, count: wall.count, speed: wall.speed, colour: !!wall.colour },
    mosaic,
    breathe,
    grids,
    free: freeSnapshot(layout),
  });
  // Every change is the last set-up from now on (kept in the vault).
  useEffect(() => {
    if (vault && restored && !shut.current) rememberSetup(setupNow(true));
  }, [vault, restored, layout, panels, master, wall, mosaic, breathe, grids]); // eslint-disable-line react-hooks/exhaustive-deps
  // …with where each panel is: now and then while it plays, and when you leave.
  const noteSpots = useRef(() => {});
  const noted = useRef('');
  noteSpots.current = () => {
    if (!vault || !restored || !n || shut.current) return;
    const spots = panels.slice(0, n).map(spotOf).join();
    if (spots === noted.current) return;
    noted.current = spots;
    rememberSetup(setupNow(true));
  };
  useEffect(() => {
    const t = setInterval(() => noteSpots.current(), SPOTS_MS);
    return () => {
      clearInterval(t);
      noteSpots.current();
      keepSetup();
    };
  }, []);
  const saveLayout = async (name: string) => {
    const settings = setupNow();
    await api.saveNamed('layout', { id: null, name, settings });
    setLayouts(await api.listNamed<LayoutSettings>('layout'));
  };
  /** Puts it on the screen; done once every panel has what it shows. */
  const loadLayout = async (l: Named<LayoutSettings>, byHand = true) => {
    if (byHand) early.current.all = true;
    const filling: Promise<void>[] = [];
    asked.current.clear();
    const s = l.settings;
    const id = restoreFree(s.layout ?? String(s.n ?? 4), s.free, l.id ?? l.name);
    const count = isWallLayout(id) ? 0 : layoutDef(id).count;
    const fresh = Array.from({ length: MAX_PANELS }, (_, i) => blank(vault, s.panels?.[i]?.settings ? normalize(s.panels[i].settings) : undefined));
    setPanels(fresh);
    changeLayout(id, false);
    setMaster(typeof s.master === 'number' ? s.master : 0.8);
    (s.panels ?? []).slice(0, count).forEach((p, i) => p.source && filling.push(assign(i, p.source, p.at)));
    if (s.wall) {
      setWall({ ...blankWall(), count: WALL_SIZES.includes(s.wall.count) ? s.wall.count : 20, speed: s.wall.speed ?? 'normal', colour: s.wall.colour === true });
      if (s.wall.source) filling.push(assign('wall', s.wall.source));
    }
    if (s.mosaic) setMosaic(normalizeMosaic(s.mosaic));
    if (s.breathe) setBreathe(normalizeBreathe(s.breathe));
    if (s.grids) setGrids(normalizeGridModes(s.grids));
    await Promise.all(filling);
  };

  const layoutItems = useMemo(() => [
    ...layouts.map((l) => ({ label: l.name, onSelect: () => void loadLayout(l) })),
    ...free.list.map((l, i) => ({ label: l.name, hint: 'my layout', sepBefore: i === 0 && layouts.length > 0, onSelect: () => changeLayout(l.id) })),
    { label: 'Edit layout…', sepBefore: true, onSelect: () => openEditor() },
    { label: 'Save this layout…', onSelect: () => setSaving(true), disabled: !vault },
    ...layouts.map((l) => ({ label: `Delete “${l.name}”`, danger: true, onSelect: async () => {
      if (l.id == null) return;
      const list = async () => setLayouts(await api.listNamed<LayoutSettings>('layout'));
      try {
        await api.deleteNamed('layout', l.id);
        pushUndo(`Deleted the layout “${l.name}”`, async () => {
          await api.saveNamed('layout', { id: null, name: l.name, settings: l.settings });
          await list();
        });
        say(`Deleted the layout “${l.name}” · Ctrl+Z brings it back`, 'done');
        await list();
      } catch (e) {
        say(`Couldn't delete the layout: ${errText(e)}`, 'problem');
      }
    } })),
  ], [layouts, vault, free.list, layout, stage, solo]); // eslint-disable-line react-hooks/exhaustive-deps

  const pickMenu = (idx: number | 'wall') => [
    ...(vault ? [
      ...(cameFrom ? [{ label: `“${sourceLabel(cameFrom)}”`, hint: 'where you were', onSelect: () => assign(idx, cameFrom) }] : []),
      { label: 'A folder…', onSelect: () => setPicking({ panel: idx, kind: 'folder' }) },
      { label: 'Tags…', onSelect: () => setPicking({ panel: idx, kind: 'tags' }) },
      { label: 'Favourites', onSelect: () => assign(idx, { t: 'favourites' }) },
      { label: 'Everything in the vault', onSelect: () => assign(idx, { t: 'all' }) },
    ] : []),
    { label: 'Files on this PC…', onSelect: () => pickLocal(idx, false) },
    { label: 'A folder on this PC…', onSelect: () => pickLocal(idx, true) },
    ...(idx !== 'wall' && n > 1 && panels[idx]?.source && panels[idx].items.length
      ? [{ label: 'Same in every window', hint: 'each at its own spot', sepBefore: true, onSelect: () => applyToAll(idx, ['source']) }] : []),
    ...(idx !== 'wall' && panels[idx]?.source
      ? [{ label: 'Clear this panel', danger: true, onSelect: () => {
        asked.current.delete(idx);
        update(idx, { source: null, items: [], error: undefined });
      } }] : []),
  ];

  const pickLocal = async (idx: number | 'wall', directory: boolean) => {
    if (!inTauri) return;
    const r = await open({ directory, multiple: true, title: directory ? 'Play a folder' : 'Play files',
      filters: directory ? undefined : [{ name: 'Media', extensions: ['mp4', 'm4v', 'webm', 'gif', 'webp', 'png', 'apng', 'jpg', 'jpeg', 'jpe', 'jfif', 'avif', 'bmp', 'pdf', 'txt'] }] });
    const paths = Array.isArray(r) ? r : r ? [r] : [];
    if (paths.length) assign(idx, { t: 'local', paths, title: 'Files' });
  };

  // ---- one panel ---------------------------------------------------------------------------

  /** "Repeat this one" and the fit menu (with "Apply to every window…"), in each panel's controls. */
  const panelTools = (i: number) => {
    const ps = panels[i].settings;
    const set = (x: Partial<PlaybackSettings>) => setPanels((all) => all.map((p, j) => (j === i ? { ...p, settings: { ...p.settings, ...x } } : p)));
    return (
      <>
        <button type="button" className={`pbtn${ps.repeatThis ? ' on' : ''}`} aria-pressed={!!ps.repeatThis}
          aria-label="Stay on this one" title={ps.repeatThis ? 'Staying on this one: click to go on with the slideshow' : 'Stay on this one: a picture stays, a video plays again and again'}
          onClick={() => set({ repeatThis: !ps.repeatThis })}><LoopIcon size={14} /><small>1</small></button>
        <Dropdown up className="pbtn wide" label={FIT_NAMES[ps.fit] ?? 'Fit'} title="How it fits, and copying to every window" ariaLabel="Fit"
          items={() => [
            { label: 'Fit', hint: 'the whole picture', checked: ps.fit === 'contain', onSelect: () => set({ fit: 'contain' }) },
            { label: 'Fill', hint: 'crops the edges', checked: ps.fit === 'cover', onSelect: () => set({ fit: 'cover' }) },
            { label: 'Original size', hint: 'never made bigger', checked: ps.fit === 'original', onSelect: () => set({ fit: 'original' }) },
            { label: 'Blurred background', hint: 'instead of black', checked: !!ps.blurBg, disabled: ps.fit === 'cover', sepBefore: true, onSelect: () => set({ blurBg: !ps.blurBg }) },
            ...lookMenuItems(ps, set),
            ...(n > 1 ? [{ label: 'Apply to every window…', sepBefore: true, onSelect: () => setApplyFrom(i) }] : []),
          ]} />
      </>
    );
  };

  const applyToAll = (from: number, parts: ApplyPart[]) => {
    const src = panels[from];
    const patch = pickSettings(src.settings, parts);
    // The same things to show, as this panel found them (the library isn't asked again for every window).
    const show = parts.includes('source') && src.source;
    if (show) {
      if (solo != null) exitSolo(); // (the windows it gives it to start playing)
      panels.forEach((_, j) => j < n && j !== from && asked.current.delete(j)); // (what was still on its way for them doesn't come any more)
    }
    setPanels((all) => {
      const same: Panel[] = [all[from]];
      return all.map((p, j) => {
        if (j >= n || j === from) return p;
        const next: Panel = { ...p, settings: { ...p.settings, ...patch } };
        if (!show) return next;
        // Each at a spot of its own.
        next.startKey = ownSpot(next, src.items, same) ?? freeSpot(src.items, next.settings.order, []);
        Object.assign(next, { source: src.source, items: src.items, error: src.error, chosen: (p.chosen ?? 0) + 1 });
        same.push({ ...next, id: -1 - j }); // (what it plays now says nothing about where it will be)
        return next;
      });
    });
  };

  const shapes = useMemo(() => (def.kind === 'shape' && !isWall ? buildShapes(def.id, stage.w, stage.h) : []), [def, isWall, stage.w, stage.h]);
  const shaped = shapes.length > 0;

  const panelBody = (p: Panel, i: number) => {
    const alone = solo === i;
    if (p.source && p.items.length)
      return (
        // A panel that fails while drawing shows a note instead of taking the whole window down.
        <ErrorBoundary key={p.chosen ?? 0} name="a multi-screen panel" fallback={<div className="muted" style={{ padding: 16 }}>This panel ran into a problem. Choose what to show again.</div>}>
        <Player
          ref={(h) => { handles.current[i] = h; }}
          items={p.items}
          startKey={p.startKey}
          settings={p.settings}
          onSettings={(s) => update(i, { settings: s })}
          // Fit / Original size in a shape: the whole media inside the shape's outline.
          fitArea={shaped && !alone && shapes[i] ? (a) => fitRectInShape(turnedShape(shapes[i]), a) : undefined}
          autoSlideshow
          onCurrent={(it) => void (it ? at.current.set(p.id, it.key) : at.current.delete(p.id))}
          onPaused={() => bump((x) => x + 1)}
          masterVolume={master}
          masterMuted={masterMuted}
          compact
          bare={shaped && !alone}
          clean={clean}
          controlsOnMouse={controlsOnMouse}
          onFavourite={vault ? favouriteWithUndo : undefined}
          activityId={`panel-${p.id}`}
          title={<span className="chip-dark ellipsis">{n > 1 ? `${i + 1} · ` : ''}{sourceLabel(p.source)}</span>}
          panelExtra={
            <>
              {panelTools(i)}
              <SettingsMenu compact s={p.settings} set={(x) => update(i, { settings: { ...p.settings, ...x } })} />
              <Dropdown up className="pbtn wide" label="Source…" items={pickMenu(i)} />
              {n > 1 && (
                <button type="button" className="pbtn" title={alone ? 'Back to all panels (double-click or Esc)' : 'Watch this one alone (double-click)'}
                  aria-label={alone ? 'Back to all panels' : 'Watch this one alone'} onClick={() => toggleSolo(i)}>
                  {alone ? <GridIcon size={14} /> : <FullscreenIcon size={14} />}
                </button>
              )}
            </>
          }
        />
        </ErrorBoundary>
      );
    if (shaped && !alone)
      return (
        <div className="panel-empty mini">
          {p.error && <span className="error-text">{p.error}</span>}
          <b>{i + 1}</b>
        </div>
      );
    return (
      <div className="panel-empty">
        {p.error && <span className="error-text">{p.error}</span>}
        <ImportIcon size={26} />
        <b>{n > 1 ? `Panel ${i + 1}` : 'Nothing playing'}</b>
        <span className="muted">Drop files or a folder from Windows here{vault ? ', or choose from the vault' : ''}.</span>
        <Dropdown className="btn btn-sm" label="Choose what to play ▾" items={pickMenu(i)} />
      </div>
    );
  };

  // Controls for a shaped panel float at its centre, outside its clipped shape.
  const setHoverSoon = (i: number | null) => {
    if (hoverTimer.current) clearTimeout(hoverTimer.current);
    if (i == null) hoverTimer.current = setTimeout(() => setHover(null), 350);
    else setHover(i);
  };
  const hoverBar = (i: number) => {
    const sp = shapes[i];
    const p = panels[i];
    const h = handles.current[i];
    if (!sp) return null;
    const muted = p.settings.muted || masterMuted;
    return (
      <div className="shape-bar" style={{ left: Math.max(150, Math.min(stage.w - 150, sp.anchor.x)), top: Math.max(40, Math.min(stage.h - 40, sp.anchor.y)) }}
        onPointerEnter={() => setHoverSoon(i)} onPointerLeave={() => setHoverSoon(null)}>
        <span className="chip-dark ellipsis">{i + 1} · {sourceLabel(p.source)}</span>
        {p.items.length > 0 && h && (
          <div className="row" style={{ gap: 4 }}>
            <button type="button" className="pbtn" aria-label="Previous" onClick={() => h.prev()}><PrevIcon size={14} /></button>
            <button type="button" className="pbtn main" aria-label={h.isPaused() ? 'Play' : 'Pause'}
              onClick={() => { h.setPaused(!h.isPaused()); bump((x) => x + 1); }}>
              {h.isPaused() ? <PlayIcon size={14} /> : <PauseIcon size={14} />}
            </button>
            <button type="button" className="pbtn" aria-label="Next" onClick={() => h.next()}><NextIcon size={14} /></button>
            <button type="button" className={`pbtn${muted ? '' : ' on'}`} aria-label={muted ? 'Sound off — turn on' : 'Sound on — mute'}
              onClick={() => {
                const muted = !p.settings.muted;
                const volume = muted ? p.settings.volume : unmuteVolume(p.settings.volume);
                rememberSound(muted, volume);
                update(i, { settings: { ...p.settings, muted, volume } });
              }}>{muted ? <MuteIcon size={14} /> : <SoundIcon size={14} />}</button>
            <input type="range" min={0} max={1} step={0.01} value={p.settings.volume} aria-label="Volume" className="vol"
              onChange={(e) => {
                rememberSound(false, Number(e.target.value));
                update(i, { settings: { ...p.settings, volume: Number(e.target.value), muted: false } });
              }} />
            {panelTools(i)}
            <SettingsMenu compact s={p.settings} set={(x) => update(i, { settings: { ...p.settings, ...x } })} />
            <button type="button" className="pbtn" title="Watch this one alone (double-click)" aria-label="Watch this one alone" onClick={() => enterSolo(i)}>
              <FullscreenIcon size={14} />
            </button>
          </div>
        )}
        <Dropdown up className="btn btn-sm glass" label={p.source ? 'Source…' : 'Choose what to play ▾'} items={pickMenu(i)} />
      </div>
    );
  };

  // ---- render --------------------------------------------------------------------------------

  const cols = def.cols ?? 2;
  const rows = Math.ceil(n / cols);
  const shown = panels.slice(0, n);
  const currentShape = SHAPE_LAYOUTS.find((l) => l.id === layout) ?? (freeEntry(layout) ? def : undefined);
  const openEditor = (from = layout, empty = false) => {
    if (solo != null) exitSolo();
    setShapeMenu(false);
    setEditing(empty ? { boxes: [], dbId: null, name: null } : free.startEdit(from, stage.w, stage.h));
  };
  const endEdit = async (boxes: Parameters<typeof free.commit>[0], asName?: string) => {
    if (!editing) return;
    const id = await free.commit(boxes, editing, asName);
    setEditing(null);
    changeLayout(id);
  };
  return (
    <div className={`multi${clean ? ' clean' : ''}${clean && !mouse ? ' no-cursor' : ''}`} onMouseMove={(e) => { pointer.current = { x: e.clientX, y: e.clientY }; pokeMouse(); }}>
      {showBar && !editing && (
        <div className={`mbar${clean ? ' floating' : ''}`}>
          {!vault && <span className="brand-sm">Player</span>}
          <div role="group" aria-label="Layout" className="seg">
            {GRID_LAYOUTS.map((g) => (
              <button key={g.id} type="button" className={g.id === layout ? 'on' : ''} aria-label={g.name} onClick={() => changeLayout(g.id)}>{g.count}</button>
            ))}
          </div>
          <div className="dropdown">
            <button type="button" className={`btn btn-sm${currentShape ? ' accent-soft' : ''}`} aria-expanded={shapeMenu} onClick={() => setShapeMenu((o) => !o)}>
              {currentShape ? currentShape.name : 'Shapes'} ▾
            </button>
            {shapeMenu && (
              <div className="menu shape-menu" role="menu" onMouseLeave={() => setShapeMenu(false)}>
                {SHAPE_GROUPS.map((g) => [
                  <div key={`h-${g.name}`} className="shape-group" role="presentation">{g.name}</div>,
                  ...g.layouts.map((l) => (
                    <button key={l.id} type="button" role="menuitemradio" aria-checked={l.id === layout} className={`shape-pick${l.id === layout ? ' on' : ''}`}
                      onClick={() => { changeLayout(l.id); setShapeMenu(false); }}>
                      <LayoutThumb id={l.id} />
                      <span>{l.name}</span>
                      <span className="faint">{l.count} panels</span>
                    </button>
                  )),
                ])}
                <MyLayoutsMenu free={free} current={layout} thumb={(id) => <LayoutThumb id={id} />} onPick={(id) => { changeLayout(id); setShapeMenu(false); }}
                  onEdit={(id) => openEditor(id)} onNew={() => openEditor(layout, true)} />
              </div>
            )}
          </div>
          {vault && (
            <button type="button" className={`btn btn-sm${layout === 'wall' ? ' accent-soft' : ''}`} onClick={() => changeLayout('wall')}
              title="Many small tiles that swap at random">Wall</button>
          )}
          {vault && (
            <button type="button" className={`btn btn-sm${isMosaic ? ' accent-soft' : ''}`} onClick={() => changeLayout('mosaic')}
              title="The whole screen filled edge to edge, every picture and video in its own shape">Mosaic</button>
          )}
          {vault && (
            <button type="button" className={`btn btn-sm${isBreathe ? ' accent-soft' : ''}`} onClick={() => changeLayout('breathe')}
              title="One to four big pictures at a time that slowly breathe, and can beat like a heart to your music">Breathe slideshow</button>
          )}
          {vault && <GridModeButtons current={layout} onPick={(id) => changeLayout(id)} />}
          <button type="button" className="btn btn-sm" onClick={() => openEditor()} title="Draw your own layout from boxes">Edit layout</button>
          {gridMode ? (
            <GridModeBar mode={gridMode} s={grids} set={setGrids} source={<Dropdown label={`Source: ${sourceLabel(wall.source)} ▾`} items={pickMenu('wall')} />} />
          ) : isBreathe ? (
            <BreatheControls s={breathe} set={setBreathe} source={<Dropdown label={`Source: ${sourceLabel(wall.source)} ▾`} items={pickMenu('wall')} />} />
          ) : isMosaic ? (
            <>
              <Dropdown label={`${MOSAIC_SIZES.find((x) => x.id === mosaic.size)?.label} ▾`} title="How big the pieces are"
                items={MOSAIC_SIZES.map((x) => ({ label: x.label, checked: x.id === mosaic.size, onSelect: () => setMosaic({ size: x.id }) }))} />
              <Dropdown label={`${MOSAIC_SPEEDS.find((x) => x.id === mosaic.speed)?.label} ▾`} title="How often a piece changes"
                items={MOSAIC_SPEEDS.map((x) => ({ label: x.label, hint: `each stays about ${x.stay} s`, checked: x.id === mosaic.speed, onSelect: () => setMosaic({ speed: x.id }) }))} />
              <button type="button" className={`btn btn-sm${mosaic.sound ? ' accent-soft' : ''}`} aria-pressed={mosaic.sound} onClick={() => setMosaic({ sound: !mosaic.sound })}
                title={mosaic.sound ? 'Sound plays for the video under the mouse — click to turn it off' : 'No sound — click to hear the video under the mouse'}>
                {mosaic.sound ? <><SoundIcon size={15} /> Sound under the mouse</> : <><MuteIcon size={15} /> Sound off</>}
              </button>
              <button type="button" className={`btn btn-sm${mosaic.colour ? ' accent-soft' : ''}`} aria-pressed={mosaic.colour} onClick={() => setMosaic({ colour: !mosaic.colour })}
                title={mosaic.colour ? 'Pieces sit next to ones of similar colour, a slow rainbow across the screen — click to turn it off' : 'Put pieces next to ones of similar colour, a slow rainbow across the screen'}>
                Colour flow
              </button>
              <Dropdown label={`Source: ${sourceLabel(wall.source)} ▾`} items={pickMenu('wall')} />
            </>
          ) : isWall ? (
            <>
              <Dropdown label={`${wall.count} tiles ▾`} items={WALL_SIZES.map((c) => ({ label: `${c} tiles`, checked: c === wall.count, onSelect: () => setWall((w) => ({ ...w, count: c })) }))} />
              <Dropdown label={`${WALL_SPEEDS.find((x) => x.id === wall.speed)?.label} ▾`} title="How often tiles change"
                items={WALL_SPEEDS.map((x) => ({ label: x.label, checked: x.id === wall.speed, onSelect: () => setWall((w) => ({ ...w, speed: x.id })) }))} />
              <button type="button" className={`btn btn-sm${wall.colour ? ' accent-soft' : ''}`} aria-pressed={!!wall.colour} onClick={() => setWall((w) => ({ ...w, colour: !w.colour }))}
                title={wall.colour ? 'Tiles sit next to ones of similar colour, a slow rainbow from left to right — click to turn it off' : 'Put tiles next to ones of similar colour, a slow rainbow from left to right'}>
                Colour flow
              </button>
              <Dropdown label={`Source: ${sourceLabel(wall.source)} ▾`} items={pickMenu('wall')} />
            </>
          ) : null}
          {(!isWall || (isMosaic && mosaic.sound) || (isBreathe && breathe.sound)) && (
            <label className="row faint" style={{ gap: 8, fontSize: 13 }}>
              {isWall ? 'Volume' : 'Master'}
              <input type="range" min={0} max={1} step={0.01} value={master} onChange={(e) => setMaster(Number(e.target.value))} aria-label="Master volume" />
            </label>
          )}
          <div className="row" style={{ marginLeft: 'auto', gap: 8 }}>
            <button type="button" className="btn btn-sm" onClick={togglePause}>
              {alonePaused != null ? alonePaused ? <><PlayIcon size={13} /> Play</> : <><PauseIcon size={13} /> Pause</> : allPaused ? <><PlayIcon size={13} /> Play all</> : <><PauseIcon size={13} /> Pause all</>}
            </button>
            {!isWall && (
              <button type="button" className="btn btn-sm" onClick={() => setMasterMuted((m) => !m)} aria-pressed={masterMuted}>
                {masterMuted ? <><SoundIcon size={15} /> Unmute all</> : <><MuteIcon size={15} /> Mute all</>}
              </button>
            )}
            {vault && <Dropdown label="Layouts ▾" items={layoutItems} />}
            <button type="button" className="btn btn-sm btn-primary" onClick={toggleClean}>
              <FullscreenIcon size={15} /> {clean ? 'Leave full screen' : 'Clean full screen'} <span className="kbd-sm">F11</span>
            </button>
            <button type="button" className="btn btn-sm" onClick={() => (solo != null ? exitSolo() : clean ? toggleClean() : onBack())}>
              {solo != null ? 'All panels' : clean ? 'Exit full screen' : vault ? 'Back to library' : 'Close player'} <span className="kbd-sm">Esc</span>
            </button>
          </div>
        </div>
      )}

      {editing ? (
        <LayoutEditor start={editing.boxes} name={editing.name} canSave={vault} onCancel={() => setEditing(null)}
          onDone={(boxes) => endEdit(boxes)} onSave={(name, boxes) => endEdit(boxes, name)} />
      ) : isWall ? (
        <div className="mstage" ref={stageRef} onContextMenu={(e) => {
          // (Wall and Mosaic have a menu of their own, with this in it.)
          const item = wallSolo ? undefined : itemOf(tileOf(e.target as Element));
          if (!item || !tileActs(item).length) return;
          e.preventDefault();
          setTileMenu({ x: e.clientX, y: e.clientY, item });
        }}>
          {heart && <span key={heart.n} className={`tile-heart${heart.on ? '' : ' off'}`} style={{ left: heart.x, top: heart.y }} aria-hidden="true"><HeartIcon filled={heart.on} size={22} /></span>}
          {gridMode ? (
            <GridModeStage mode={gridMode} s={grids} items={wall.items} error={wall.error} paused={allPaused || !!wallSolo} onOpen={setWallSolo}
              pick={<Dropdown className="btn btn-sm" label="Choose what to show ▾" items={pickMenu('wall')} />} />
          ) : isBreathe ? (
            wall.items.length ? (
              <BreatheShow items={wall.items} settings={breathe} volume={master} paused={allPaused || !!wallSolo} showStatus={showBar} onOpen={setWallSolo} />
            ) : (
              <div className="panel-empty">
                {wall.error && <span className="error-text">{wall.error}</span>}
                <GridIcon size={26} />
                <b>Breathe slideshow</b>
                <span className="muted">A calm slideshow: each picture or video slowly breathes, then fades into the next. Turn on “Beat like a heart” and it pulses with the music you are playing.</span>
                <Dropdown className="btn btn-sm" label="Choose what to show ▾" items={pickMenu('wall')} />
              </div>
            )
          ) : wall.items.length && isMosaic ? (
            <MosaicWall items={wall.items} settings={mosaic} volume={master} paused={allPaused || !!wallSolo} onOpen={setWallSolo} more={tileActs} />
          ) : isMosaic ? (
            <div className="panel-empty">
              {wall.error && <span className="error-text">{wall.error}</span>}
              <GridIcon size={26} />
              <b>Mosaic</b>
              <span className="muted">The whole screen filled edge to edge with pictures, GIFs and videos, each in its own shape. Every few seconds one changes and the rest glide to make room.</span>
              <Dropdown className="btn btn-sm" label="Choose what to show ▾" items={pickMenu('wall')} />
            </div>
          ) : wall.items.length ? (
            <Wall items={wall.items} count={wall.count} speed={wall.speed} colour={!!wall.colour} paused={allPaused || !!wallSolo} onOpen={setWallSolo} more={tileActs} />
          ) : (
            <div className="panel-empty">
              {wall.error && <span className="error-text">{wall.error}</span>}
              <GridIcon size={26} />
              <b>Wall</b>
              <span className="muted">{wall.count} tiles that each change to a new picture, GIF or video at random times. How often each one comes up counts; videos are muted.</span>
              <Dropdown className="btn btn-sm" label="Choose what to show ▾" items={pickMenu('wall')} />
            </div>
          )}
          {wallSolo && (
            <div className="wall-solo">
              <ErrorBoundary name="the wall's viewer" onError={closeWallSolo}>
              <Player items={wall.items} startKey={wallSolo.key} settings={panels[0].settings} onSettings={(s) => update(0, { settings: s })}
                keys activityId="wall-solo" onClose={closeWallSolo} undoAll={vault} clean={clean} onFullscreen={toggleClean}
                onFavourite={vault ? favouriteWithUndo : undefined} onWeight={vault ? weightWithUndo : undefined}
                onGone={(it, gone) => void (gone ? wallGone.current.add(it.key) : wallGone.current.delete(it.key))}
                title={<button type="button" className="btn btn-sm glass" onClick={closeWallSolo}><CloseIcon size={12} /> Back to the {gridMode ? GRID_MODE_INFO[gridMode].back : isMosaic ? 'mosaic' : isBreathe ? 'slideshow' : 'wall'}</button>} />
              </ErrorBoundary>
            </div>
          )}
        </div>
      ) : shaped ? (
        <div className="mstage shaped" ref={stageRef} onPointerLeave={() => setHoverSoon(null)}>
          {shown.map((p, i) => {
            const sp = shapes[i];
            if (!sp) return null;
            const alone = solo === i;
            return (
              <div key={p.id} className={`spanel${hover === i ? ' hover' : ''}${alone ? ' solo' : ''}${focus === i && !clean ? ' focus' : ''}`}
                data-drop={`player:${i}`}
                style={alone ? { zIndex: 50 } : { left: sp.box.x, top: sp.box.y, width: sp.box.w, height: sp.box.h, clipPath: `path('${sp.d}')`, zIndex: sp.z + 1 }}
                onPointerEnter={() => solo == null && setHoverSoon(i)} onPointerLeave={() => setHoverSoon(null)}
                onMouseDown={() => setFocus(i)} onDoubleClick={() => toggleSolo(i)}>
                {sp.turn && !alone ? (
                  // Tilted panels: the media is turned to line up with the shape.
                  <div className="sturn" style={{ left: sp.turn.cx - sp.turn.w / 2, top: sp.turn.cy - sp.turn.h / 2, width: sp.turn.w, height: sp.turn.h, transform: `rotate(${sp.turn.deg}deg)` }}>
                    {panelBody(p, i)}
                  </div>
                ) : panelBody(p, i)}
                {!alone && (
                  <svg className="sborder" width={sp.box.w} height={sp.box.h} aria-hidden="true">
                    <path d={sp.d} />
                  </svg>
                )}
              </div>
            );
          })}
          {hover != null && solo == null && (!clean || mouse) && hoverBar(hover)}
        </div>
      ) : (
        <div className="mgrid-panels" ref={stageRef} style={{ gridTemplateColumns: `repeat(${cols}, minmax(0, 1fr))`, gridTemplateRows: `repeat(${rows}, minmax(0, 1fr))` }}>
          {shown.map((p, i) => (
            <div key={p.id} className={`panel${i === focus && n > 1 && !clean ? ' focus' : ''}${solo === i ? ' solo' : ''}`} data-drop={`player:${i}`}
              onMouseDown={() => setFocus(i)} onDoubleClick={() => n > 1 && toggleSolo(i)}>
              {panelBody(p, i)}
            </div>
          ))}
        </div>
      )}

      {tileMenu && <ContextMenu x={tileMenu.x} y={tileMenu.y} title={tileMenu.item.name} items={tileActs(tileMenu.item)} onClose={() => setTileMenu(null)} />}
      {picking?.kind === 'folder' && (
        <FolderPicker title="Play a folder" folders={folders} confirm="Play" topLabel="Everything in the vault" onClose={() => setPicking(null)}
          onPick={async (f) => {
            if (f == null) await assign(picking.panel, { t: 'all' });
            else await assign(picking.panel, { t: 'folder', id: f, name: folders.find((x) => x.id === f)?.name ?? 'Folder', recursive: true });
          }} />
      )}
      {picking?.kind === 'tags' && (
        <TagPicker tags={tags} onClose={() => setPicking(null)} onPick={(t) => assign(picking.panel, { t: 'tags', tags: t })} />
      )}
      {applyFrom != null && (
        <ApplyDialog panel={applyFrom} onClose={() => setApplyFrom(null)} onApply={(parts) => applyToAll(applyFrom, parts)} />
      )}
      {saving && (
        <PromptDialog title="Save layout" label="Name" confirm="Save" onClose={() => setSaving(false)}
          hint="Saves the layout and each panel's source and settings (and the wall's)." onSubmit={saveLayout} />
      )}
      {free.dialogs}
    </div>
  );
}

/** "Apply to every window…": which parts of this panel to copy to the others (the last choice is remembered). */
function ApplyDialog({ panel, onApply, onClose }: { panel: number; onApply: (parts: ApplyPart[]) => void; onClose: () => void }) {
  const [parts, setParts] = useState<ApplyPart[]>(lastApplyParts);
  return (
    <Modal title="Apply to every window" onClose={onClose}>
      <p className="faint" style={{ margin: 0, fontSize: 13 }}>Copies what you tick from window {panel + 1} to all the other windows in this layout.</p>
      <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
        {APPLY_PARTS.map((p) => (
          <label key={p.id} className="check">
            <input type="checkbox" checked={parts.includes(p.id)}
              onChange={(e) => setParts((s) => (e.target.checked ? [...s, p.id] : s.filter((x) => x !== p.id)))} /> {p.label}
          </label>
        ))}
      </div>
      <div className="row" style={{ justifyContent: 'flex-end' }}>
        <button type="button" className="btn" onClick={onClose}>Cancel</button>
        <button type="button" className="btn btn-primary" disabled={!parts.length}
          onClick={() => { rememberApplyParts(parts); onApply(parts); onClose(); }}>Apply</button>
      </div>
    </Modal>
  );
}

function TagPicker({ tags, onPick, onClose }: { tags: TagCount[]; onPick: (t: string[]) => void; onClose: () => void }) {
  const [sel, setSel] = useState<string[]>([]);
  return (
    <Modal title="Play by tag" onClose={onClose}>
      <p className="faint" style={{ margin: 0, fontSize: 13 }}>Pick one or more tags. Items need all of them (folder tags count too).</p>
      <div className="row" style={{ gap: 6, maxHeight: 280, overflow: 'auto' }}>
        {tags.length ? tags.map((t) => {
          const on = sel.includes(t.name);
          return (
            <button key={t.name} type="button" className={`chip${on ? ' accent' : ''}`} aria-pressed={on}
              onClick={() => setSel((s) => (on ? s.filter((x) => x !== t.name) : [...s, t.name]))}>
              {t.name}{on && <CloseIcon size={11} />}
            </button>
          );
        }) : <span className="faint">No tags yet.</span>}
      </div>
      <div className="row" style={{ justifyContent: 'flex-end' }}>
        <button type="button" className="btn" onClick={onClose}>Cancel</button>
        <button type="button" className="btn btn-primary" disabled={!sel.length} onClick={() => { onPick(sel); onClose(); }}>Play</button>
      </div>
    </Modal>
  );
}
