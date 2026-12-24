import { describe, expect, it } from 'vitest';
import { Budget, chooseLayers, gridLayers, lightGif, MAX_CLIPS, MAX_REAL, type GridWant, type Layer, type TileWant } from './previewplan';
import { MIN_SPARE, PlayerPool, type PoolPlayer } from './videopool';
import { FRAMES, frameTimes, TINY_PIECE, tinyPieces, tinySize, tinyToSource } from './previews';

const tile = (id: number, o: Partial<TileWant> = {}): TileWant => ({ id, hasTiny: true, hasStrip: true, hovered: false, rank: id, ...o });

describe('what the tiles of the grid show', () => {
  const clip = (id: number, o: Partial<GridWant> = {}): GridWant => ({ id, kind: 'video', hasTiny: true, hasStrip: true, light: false, hovered: false, rank: id, ...o });
  const none = new Map<number, Layer>();
  const by = (m: Map<number, Layer>, l: Layer) => [...m].filter(([, x]) => x === l).map(([id]) => id).sort((a, b) => a - b);

  it('every tile plays its clip, and only the one under the mouse the video itself', () => {
    const tiles = Array.from({ length: 12 }, (_, i) => clip(i, { hovered: i === 5 }));
    expect(by(gridLayers(tiles, none, 'auto'), 'real')).toEqual([5]);
    expect(by(gridLayers(tiles, none, 'auto'), 'tiny')).toHaveLength(11);
    expect(by(gridLayers(tiles, none, 'tiny'), 'tiny')).toHaveLength(12);
  });

  it('of the videos without a clip the four nearest the middle play themselves, and keep it while they are there', () => {
    const tiles = Array.from({ length: 8 }, (_, i) => clip(i, { hasTiny: false, hasStrip: i % 2 === 0 }));
    const first = gridLayers(tiles, none, 'auto');
    expect(by(first, 'real')).toEqual([0, 1, 2, 3]);
    expect(by(first, 'flip')).toEqual([4, 6]);
    expect(by(first, 'thumb')).toEqual([5, 7]);
    // Scrolled: others are nearer the middle now, but nothing swaps.
    const moved = tiles.map((t) => ({ ...t, rank: 8 - t.id }));
    expect(by(gridLayers(moved, first, 'auto'), 'real')).toEqual([0, 1, 2, 3]);
    // Two have gone, one got its clip: the free places go to the nearest.
    const left = moved.filter((t) => t.id > 1).map((t) => (t.id === 2 ? { ...t, hasTiny: true } : t));
    const then = gridLayers(left, first, 'auto');
    expect(by(then, 'real')).toEqual([3, 5, 6, 7]);
    expect(then.get(2)).toBe('tiny');
    // The mouse on one that shows its flip-book: that one as well.
    expect(by(gridLayers(tiles.map((t) => ({ ...t, hovered: t.id === 6 })), first, 'auto'), 'real')).toEqual([0, 1, 2, 3, 6]);
  });

  it('clips only: no video plays itself, unless the mouse is on one that has no clip', () => {
    const tiles = [clip(1, { hasTiny: false }), clip(2, { hasTiny: false, hasStrip: false }), clip(3), clip(4, { hasTiny: false, hovered: true })];
    expect([...gridLayers(tiles, none, 'tiny')].sort((a, b) => a[0] - b[0])).toEqual([[1, 'flip'], [2, 'thumb'], [3, 'tiny'], [4, 'real']]);
  });

  it('GIFs play their clip; without one only a few play themselves, light ones always', () => {
    const gif = (id: number, o: Partial<GridWant> = {}) => clip(id, { kind: 'gif', hasStrip: false, hasTiny: false, ...o });
    const tiles = [gif(0, { hasTiny: true, hovered: true }), ...[1, 2, 3, 4, 5, 6].map((id) => gif(id)), gif(7, { light: true }), gif(8, { hovered: true })];
    const l = gridLayers(tiles, none, 'auto');
    expect(l.get(0)).toBe('tiny');
    expect(by(l, 'gif')).toEqual([1, 2, 3, 4, 7, 8]);
    expect(by(l, 'thumb')).toEqual([5, 6]);
    expect(by(gridLayers(tiles.map((t) => ({ ...t, rank: 9 - t.id })), l, 'auto'), 'gif')).toEqual([1, 2, 3, 4, 7, 8]);
    expect(lightGif({ size: 300_000, width: 320, height: 240 })).toBe(true);
    expect(lightGif({ size: 300_000, width: 800, height: 600 })).toBe(false);
    expect(lightGif({ size: 5_000_000, width: 320, height: 240 })).toBe(false);
    expect(lightGif({ size: 300_000, width: null, height: null })).toBe(false);
  });

  it('a tile scrolled out of view gives its place to one you see, and one that can never play takes none', () => {
    const tiles = Array.from({ length: 12 }, (_, i) => clip(i, { hasTiny: false, hasStrip: false }));
    const first = gridLayers(tiles, none, 'auto');
    const scrolled = tiles.map((t) => ({ ...t, onScreen: t.id > 3, rank: Math.abs(t.id - 7) }));
    expect(by(gridLayers(scrolled, first, 'auto'), 'real')).toEqual([5, 6, 7, 8]);
    // Places to spare: it goes on.
    expect(by(gridLayers(scrolled.slice(0, 6), first, 'auto'), 'real')).toEqual([2, 3, 4, 5]);
    const dud = tiles.map((t) => ({ ...t, cantPlay: t.id < 4 }));
    expect(by(gridLayers(dud, first, 'auto'), 'real')).toEqual([4, 5, 6, 7]);
  });

  it('a tile the mouse was on goes on with its clip, however many there are', () => {
    const tiles = Array.from({ length: 40 }, (_, i) => clip(i));
    const on = gridLayers(tiles.map((t) => ({ ...t, hovered: t.id === 3 })), gridLayers(tiles, none, 'auto'), 'auto');
    expect(on.get(3)).toBe('real');
    expect(gridLayers(tiles, on, 'auto').get(3)).toBe('tiny');
  });

  it('a page of very many small tiles plays only so many clips', () => {
    const tiles = Array.from({ length: 50 }, (_, i) => clip(i));
    const l = gridLayers(tiles, none, 'auto');
    expect(by(l, 'tiny')).toEqual(Array.from({ length: MAX_CLIPS }, (_, i) => i));
    expect(by(l, 'flip')).toHaveLength(50 - MAX_CLIPS);
    expect(by(gridLayers(tiles.map((t) => ({ ...t, rank: 50 - t.id })), l, 'auto'), 'tiny')).toEqual(by(l, 'tiny'));
  });
});

describe('which cards of the river play the real video', () => {
  it('hover always plays the real video, even with no budget or tiny clips only', () => {
    const l = chooseLayers([tile(1), tile(2, { hovered: true })], 0, 'tiny');
    expect(l.get(2)).toBe('real');
    expect(l.get(1)).toBe('tiny');
  });

  it('gives the budget to the most important tiles and the best stand-in to the rest', () => {
    const l = chooseLayers([tile(3), tile(1), tile(2, { hasTiny: false }), tile(4, { hasTiny: false, hasStrip: false })], 2, 'auto');
    // Tile 4 has nothing else that moves, so it comes first; then the best ranked.
    expect(l.get(4)).toBe('real');
    expect(l.get(1)).toBe('real');
    expect(l.get(2)).toBe('flip');
    expect(l.get(3)).toBe('tiny');
  });

  it('a tile with nothing made yet shows its thumbnail when there is no budget', () => {
    expect(chooseLayers([tile(1, { hasTiny: false, hasStrip: false })], 0, 'auto').get(1)).toBe('thumb');
  });

  it('never more than MAX_REAL at once', () => {
    const tiles = Array.from({ length: 40 }, (_, i) => tile(i));
    const l = chooseLayers(tiles, 1000, 'auto');
    expect([...l.values()].filter((x) => x === 'real')).toHaveLength(MAX_REAL);
  });
});

describe('the real-video budget', () => {
  const smooth = { frames: 300, dropped: 1, slowShare: 0, avgFrameMs: 16.7 };
  it('grows while the PC keeps up and more tiles want it', () => {
    const b = new Budget(2);
    let n = b.look({ ...smooth, real: 2, wanted: 20 }, 0);
    expect(n).toBe(4);
    n = b.look({ ...smooth, real: 4, wanted: 20 }, 2000);
    expect(n).toBe(6);
    n = b.look({ ...smooth, real: 6, wanted: 20 }, 4000);
    expect(n).toBe(10); // a longer calm grows faster
    // Not beyond what is wanted.
    expect(b.look({ ...smooth, real: 10, wanted: 11 }, 6000)).toBe(11);
  });

  it("doesn't grow while the budget isn't used", () => {
    const b = new Budget(4);
    expect(b.look({ ...smooth, real: 1, wanted: 20 }, 0)).toBe(4);
  });

  it('halves on dropped frames or a stuttering window, and stays there for a minute', () => {
    const b = new Budget(8);
    expect(b.look({ real: 8, wanted: 20, frames: 400, dropped: 80, slowShare: 0, avgFrameMs: 17 }, 0)).toBe(4);
    expect(b.look({ ...smooth, real: 4, wanted: 20 }, 2000)).toBe(4);
    expect(b.look({ ...smooth, real: 4, wanted: 20 }, 30_000)).toBe(4);
    // After a minute it may try again.
    expect(b.look({ ...smooth, real: 4, wanted: 20 }, 61_000)).toBeGreaterThan(4);
    const j = new Budget(6);
    expect(j.look({ real: 6, wanted: 6, frames: 0, dropped: 0, slowShare: 0.3, avgFrameMs: 40 }, 0)).toBe(3);
    expect(j.look({ real: 3, wanted: 6, frames: 0, dropped: 0, slowShare: 0.3, avgFrameMs: 40 }, 2000)).toBe(1);
    expect(j.look({ real: 1, wanted: 6, frames: 0, dropped: 0, slowShare: 0.3, avgFrameMs: 40 }, 4000)).toBe(0);
  });

  it('struggling twice within minutes: it stays there for good', () => {
    const b = new Budget(8);
    const bad = { frames: 400, dropped: 80, slowShare: 0, avgFrameMs: 17 };
    expect(b.look({ ...bad, real: 8, wanted: 20 }, 0)).toBe(4);
    expect(b.look({ ...smooth, real: 4, wanted: 20 }, 2000)).toBe(4);
    expect(b.look({ ...smooth, real: 4, wanted: 20 }, 62_000)).toBe(6);
    expect(b.look({ ...bad, real: 6, wanted: 20 }, 64_000)).toBe(3);
    for (let t = 66_000; t < 3_600_000; t += 20_000) expect(b.look({ ...smooth, real: 3, wanted: 20 }, t)).toBe(3);
    // Still lower when even that is too much.
    expect(b.look({ ...bad, real: 3, wanted: 20 }, 3_600_000)).toBe(1);
    expect(b.look({ ...smooth, real: 1, wanted: 20 }, 9_000_000)).toBe(1);
  });

  it('one bad stretch counts once, however long it is', () => {
    const b = new Budget(8);
    const bad = { frames: 400, dropped: 80, slowShare: 0, avgFrameMs: 17 };
    expect(b.look({ ...bad, real: 8, wanted: 20 }, 0)).toBe(4);
    expect(b.look({ ...bad, real: 4, wanted: 20 }, 2000)).toBe(2);
    expect(b.look({ ...smooth, real: 2, wanted: 20 }, 4000)).toBe(2);
    expect(b.look({ ...smooth, real: 2, wanted: 20 }, 63_000)).toBeGreaterThan(2);
  });

  it('smooth means smooth for this screen', () => {
    // 180 Hz: a frame every 5.6 ms. 12 ms a frame is less than half of it.
    const b = new Budget(4);
    expect(b.look({ ...smooth, avgFrameMs: 5.6, real: 4, wanted: 20 }, 0)).toBe(6);
    expect(b.look({ ...smooth, avgFrameMs: 8.5, real: 6, wanted: 20 }, 2000)).toBe(6);
    expect(b.look({ ...smooth, avgFrameMs: 12, real: 6, wanted: 20 }, 4000)).toBe(3);
  });

  it('leaves the budget alone when nothing plays', () => {
    const b = new Budget(3);
    expect(b.look({ real: 0, wanted: 0, frames: 0, dropped: 0, slowShare: 1, avgFrameMs: 99 }, 0)).toBe(3);
  });
});

class FakePlayer implements PoolPlayer {
  static made = 0;
  src = '';
  paused = true;
  inPage = false;
  constructor() {
    FakePlayer.made++;
  }
  pause() {
    this.paused = true;
  }
  play() {
    this.paused = false;
    return Promise.resolve();
  }
  remove() {
    this.inPage = false;
  }
  removeAttribute(n: string) {
    if (n === 'src') this.src = '';
  }
  load() {}
}

describe('player pool', () => {
  it('hands players leaving the screen to tiles coming in instead of making new ones', () => {
    const pool = new PlayerPool(() => new FakePlayer(), () => null);
    // 12 tiles on screen.
    let shown = Array.from({ length: 12 }, (_, i) => {
      const p = pool.acquire(`v${i}`);
      p.src = `v${i}`;
      pool.play(p);
      return p;
    });
    expect(pool.stats.created).toBe(12);
    // Scroll: 100 times, the top row of 4 leaves and a new row comes in.
    for (let step = 0; step < 100; step++) {
      const leaving = shown.slice(0, 4);
      leaving.forEach((p) => pool.release(p));
      expect(leaving.every((p) => p.paused)).toBe(true);
      const coming = Array.from({ length: 4 }, (_, k) => {
        const src = `v${12 + step * 4 + k}`;
        const p = pool.acquire(src);
        p.src = src;
        return p;
      });
      shown = [...shown.slice(4), ...coming];
    }
    expect(pool.stats.created).toBe(12);
    expect(pool.stats.reused).toBe(400);
    expect(pool.stats.inUse).toBe(12);
  });

  it('grows to as many as are needed, and lets go of spares when far bigger', () => {
    let tidy: (() => void) | null = null;
    const pool = new PlayerPool(() => new FakePlayer(), (fn) => {
      tidy = fn;
      return null;
    });
    const many = Array.from({ length: 60 }, (_, i) => pool.acquire(`v${i}`));
    expect(pool.stats.inUse).toBe(60);
    many.slice(0, 56).forEach((p) => pool.release(p));
    // Spares are kept for a moment (a burst of tiles coming in takes them)…
    expect(pool.stats.spare).toBe(56);
    // …then 4 in use keep MIN_SPARE spares (more while many are in use).
    tidy!();
    expect(pool.stats.spare).toBe(MIN_SPARE);
    expect(pool.stats.dropped).toBe(56 - MIN_SPARE);
  });

  it('prefers a spare that already has the video loaded', () => {
    const pool = new PlayerPool(() => new FakePlayer(), () => null);
    const a = pool.acquire('a');
    a.src = 'a';
    const b = pool.acquire('b');
    b.src = 'b';
    pool.release(a);
    pool.release(b);
    expect(pool.acquire('a')).toBe(a);
    expect(pool.stats.warm).toBe(1);
  });

  it('pauses everything and carries on with what was playing', () => {
    const pool = new PlayerPool(() => new FakePlayer(), () => null);
    const a = pool.acquire('a');
    const b = pool.acquire('b');
    pool.play(a);
    pool.pauseAll();
    expect(a.paused).toBe(true);
    // A tile asking to play while paused waits.
    pool.play(b);
    expect(b.paused).toBe(true);
    pool.resumeAll();
    expect(a.paused).toBe(false);
    expect(b.paused).toBe(false);
  });

  it('on lock, every player lets go of its video and none is kept', () => {
    const pool = new PlayerPool(() => new FakePlayer(), () => null);
    const shown = ['a', 'b', 'c'].map((s) => {
      const p = pool.acquire(s);
      p.src = s;
      pool.play(p);
      return p;
    });
    const spare = ['d', 'e'].map((s) => {
      const p = pool.acquire(s);
      p.src = s;
      return p;
    });
    spare.forEach((p) => pool.release(p));
    expect(pool.stats.spare).toBe(2);
    pool.clearAll();
    expect([...shown, ...spare].every((p) => p.src === '' && p.paused)).toBe(true);
    expect(pool.stats.spare).toBe(0);
    // Tiles letting go afterwards: dropped, not kept for the next tile.
    shown.forEach((p) => pool.release(p));
    expect(pool.stats.spare).toBe(0);
    expect(pool.stats.inUse).toBe(0);
    expect(pool.stats.dropped).toBe(5);
    // After unlocking, new tiles get new players.
    expect(shown).not.toContain(pool.acquire('a'));
  });
});

describe('tiny clips', () => {
  it('uses the same moments as the frame strip in long videos', () => {
    const p = tinyPieces(600);
    expect(p.piece).toBe(TINY_PIECE);
    const strip = frameTimes(600);
    expect(p.starts).toEqual([0, 12, 24, 36].map((i) => expect.closeTo(strip[i], 3)));
    expect(p.starts.length * p.piece).toBe(6);
    expect(FRAMES / 4 / 8).toBe(TINY_PIECE);
  });

  it('is the start of a short video', () => {
    expect(tinyPieces(3)).toEqual({ starts: [0], piece: 2.95 });
    expect(tinyPieces(9)).toEqual({ starts: [0], piece: 6 });
    expect(tinyPieces(0).starts).toEqual([0]);
  });

  it('maps a moment of the tiny clip back to the real video', () => {
    expect(tinyToSource(0, 600)).toBe(60);
    expect(tinyToSource(1.6, 600)).toBeCloseTo(198.1);
    expect(tinyToSource(6.5, 600)).toBeCloseTo(60.5); // it loops
    expect(tinyToSource(2, 4)).toBe(2);
  });

  it('is small and even-sized, never bigger than the video', () => {
    expect(tinySize(1920, 1080)).toEqual({ w: 960, h: 540 });
    expect(tinySize(1080, 1920)).toEqual({ w: 540, h: 960 });
    expect(tinySize(321, 181)).toEqual({ w: 320, h: 180 });
    expect(tinySize(4000, 3)).toEqual({ w: 960, h: 2 });
  });
});
