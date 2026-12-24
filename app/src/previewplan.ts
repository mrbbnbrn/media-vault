// What each playing tile of the grid shows, and how many videos the river plays.
// Pure rules, so they can be tested.
//
// The grid: tiles play their small preview clip (previews.ts), always: nine
// 4K videos at once fill a graphics card's video decoder completely, nine
// clips take a fifth of it. The video itself plays only under the mouse, and
// for a few tiles that have no clip yet (they keep it: nothing swaps back
// and forth). Nothing is measured and nothing grows.
//
// The river (riverplay.ts): cards play their clip too, and the real video as
// long as the PC keeps up (`Budget`).

/** 'thumb': only the still; 'flip': the flip-book; 'tiny': the preview clip; 'gif': the GIF itself; 'real': the video itself. */
export type Layer = 'thumb' | 'flip' | 'tiny' | 'gif' | 'real';

// ---- the grid ------------------------------------------------------------------------------------

/** Tiles without a clip that play the video (or the GIF) itself: at most this many of each, nearest the middle. */
export const MAX_ORIGINALS = 4;
/** Clips playing at once (a grid of many small tiles): about two thirds of what a graphics card's decoder can do. */
export const MAX_CLIPS = 30;
/** The video itself starts once the mouse has stayed on its tile this long (ms): sweeping over tiles starts nothing. */
export const HOVER_SETTLE_MS = 250;
/** A tile that plays goes on until it is this far off screen (px). */
export const KEEP_PX = 200;

/** A GIF this small plays as it is and gets no clip (cmd_media.rs LIGHT_GIF… is the same rule). */
export function lightGif(it: { size: number; width?: number | null; height?: number | null }): boolean {
  return it.size <= 1 << 20 && !!it.width && !!it.height && it.width * it.height <= 120_000;
}

export interface GridWant {
  id: number;
  kind: 'video' | 'gif';
  hasTiny: boolean;
  hasStrip: boolean;
  /** A GIF that costs next to nothing to play as it is. */
  light: boolean;
  /** The mouse has rested on it a moment. */
  hovered: boolean;
  /** Smaller = nearer the middle of the view. */
  rank: number;
  /** Not scrolled out of view (those just outside go on only while there are places to spare). Default: it is. */
  onScreen?: boolean;
  /** The file itself couldn't be played here: it takes no place among those that play it. */
  cantPlay?: boolean;
}

/**
 * What every playing tile of the grid shows. `before`: what each showed last (a tile keeps its
 * place among the few that play something heavy for as long as it is on screen).
 * `most`: how many tiles without a clip may play the video or GIF itself.
 */
export function gridLayers(tiles: GridWant[], before: ReadonlyMap<number, Layer>, quality: 'auto' | 'tiny', most = MAX_ORIGINALS): Map<number, Layer> {
  const out = new Map<number, Layer>();
  // What is on screen first; there those that had a place, then the nearest.
  const seen = (t: GridWant) => Number(t.onScreen !== false);
  const inLine = (...ls: Layer[]) => {
    const had = (t: GridWant) => Number(ls.includes(before.get(t.id) ?? 'thumb'));
    return (a: GridWant, b: GridWant) => seen(b) - seen(a) || had(b) - had(a) || a.rank - b.rank;
  };
  const still = (t: GridWant): Layer => (t.hasStrip ? 'flip' : 'thumb');
  const pointedAt = (t: GridWant) => t.hovered && t.kind === 'video' && (quality === 'auto' || !t.hasTiny);
  for (const t of tiles) if (pointedAt(t)) out.set(t.id, 'real');
  const clips = tiles.filter((t) => t.hasTiny && !out.has(t.id)).sort((a, b) => Number(b.hovered) - Number(a.hovered) || inLine('tiny', 'real')(a, b));
  clips.forEach((t, i) => out.set(t.id, i < MAX_CLIPS ? 'tiny' : still(t)));
  // Clips only: a video without one shows its flip-book; the mouse still plays it.
  for (const t of tiles) if (t.cantPlay && !out.has(t.id)) out.set(t.id, still(t));
  const videos = tiles.filter((t) => t.kind === 'video' && !out.has(t.id)).sort(inLine('real'));
  videos.forEach((t, i) => out.set(t.id, quality === 'auto' && i < most ? 'real' : still(t)));
  const gifs = tiles.filter((t) => t.kind === 'gif' && !out.has(t.id) && !t.light && !t.hovered).sort(inLine('gif'));
  gifs.forEach((t, i) => out.set(t.id, i < most ? 'gif' : 'thumb'));
  for (const t of tiles) if (!out.has(t.id)) out.set(t.id, 'gif');
  return out;
}

// ---- the river -----------------------------------------------------------------------------------

export interface TileWant {
  id: number;
  hasTiny: boolean;
  hasStrip: boolean;
  hovered: boolean;
  /** Smaller = more important (e.g. distance from the middle of the view). */
  rank: number;
}

/** Most tiles playing the real video at once, however fast the PC is. */
export const MAX_REAL = 16;

/** What every playing tile shows: hovered → real; then by rank while the budget lasts; else its best stand-in. */
export function chooseLayers(tiles: TileWant[], budget: number, quality: 'auto' | 'tiny'): Map<number, Layer> {
  const out = new Map<number, Layer>();
  const standIn = (t: TileWant): Layer => (t.hasTiny ? 'tiny' : t.hasStrip ? 'flip' : 'thumb');
  let left = quality === 'tiny' ? 0 : Math.max(0, Math.min(budget, MAX_REAL));
  for (const t of tiles) {
    if (t.hovered) {
      out.set(t.id, 'real');
      left--;
    }
  }
  // Tiles with nothing to stand in for the video come first, then the most important.
  const rest = tiles.filter((t) => !t.hovered).sort((a, b) => Number(a.hasTiny || a.hasStrip) - Number(b.hasTiny || b.hasStrip) || a.rank - b.rank);
  for (const t of rest) {
    if (left > 0) {
      out.set(t.id, 'real');
      left--;
    } else out.set(t.id, standIn(t));
  }
  return out;
}

export interface Sample {
  /** Tiles playing the real video during the last look. */
  real: number;
  /** Tiles that would like to (all playing tiles). */
  wanted: number;
  /** Video frames shown and dropped by the real videos since the last look. */
  frames: number;
  dropped: number;
  /** Share of window frames that took too long (> 50 ms) and the average frame time (ms). */
  slowShare: number;
  avgFrameMs: number;
}

/** A second struggle within this long (ms) after the last one: it stays at the lower number for good. */
export const SETTLE_WITHIN_MS = 5 * 60_000;

/**
 * Looks every couple of seconds and sets how many cards may play the real video. What counts as
 * smooth follows the screen: the best frame time seen so far (a 180 Hz screen draws every 5.6 ms;
 * 20 ms a frame is a stutter there).
 */
export class Budget {
  budget = 4;
  private ceiling = Infinity;
  private ceilingUntil = 0;
  private calm = 0;
  /** The screen's own frame time (ms): 60 Hz until faster was seen. */
  private screenMs = 1000 / 60;
  /** When it last struggled, and whether it has been smooth since. */
  private struggled = -Infinity;
  private smoothSince = false;

  constructor(start = 4) {
    this.budget = start;
  }

  /** One look (every ~2 s). Returns the new budget. */
  look(s: Sample, now: number): number {
    if (now >= this.ceilingUntil) this.ceiling = Infinity;
    if (s.avgFrameMs > 0) this.screenMs = Math.max(2, Math.min(this.screenMs, s.avgFrameMs));
    if (s.wanted === 0) return this.budget;
    const jank = s.slowShare > 0.12 || s.avgFrameMs > this.screenMs * 1.8;
    const droppy = s.frames >= 20 && s.dropped / s.frames > 0.08;
    if (jank || droppy) {
      // Struggling: back to half of what played, and remember it for a minute. The second time
      // in a few minutes it is no accident: going up and down again and again would only be restless.
      this.calm = 0;
      const again = this.smoothSince && now - this.struggled < SETTLE_WITHIN_MS;
      const was = Math.min(this.budget, s.real);
      this.budget = Math.max(0, Math.floor(was / 2));
      this.ceiling = this.budget;
      this.ceilingUntil = again || this.ceilingUntil === Infinity ? Infinity : now + 60_000;
      this.struggled = now;
      this.smoothSince = false;
      return this.budget;
    }
    const smooth = s.slowShare < 0.04 && s.avgFrameMs < this.screenMs * 1.32 && (s.frames < 20 || s.dropped / s.frames < 0.02);
    if (!smooth) {
      this.calm = 0;
      return this.budget;
    }
    this.smoothSince = true;
    this.calm++;
    // Grow only when the budget is in use and more tiles would like it.
    if (s.real >= this.budget && s.wanted > this.budget) {
      this.budget = Math.min(s.wanted, MAX_REAL, this.ceiling, this.budget + (this.calm >= 3 ? 4 : 2));
    }
    return this.budget;
  }
}
