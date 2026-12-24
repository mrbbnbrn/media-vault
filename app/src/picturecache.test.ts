import { afterEach, describe, expect, it, vi } from 'vitest';
import { bigEnough, bitmapOffThread, budgetBytes, cachedPicture, decodedFor, displayScale, forgetPictures, fullPicture, holdPicture, loadPicture, Lru, pixelsOffThread, preloadHovered, viewerOpened, type Picture, type ShownBox } from './picturecache';

const MB = 1024 * 1024;

function lru(n: number, cost = Infinity) {
  const gone: string[] = [];
  const c = new Lru<string>(n, cost, (v) => gone.push(v));
  return { c, gone };
}

describe('decoded picture cache', () => {
  it('keeps the last few, oldest out first, and a look counts as use', () => {
    const { c, gone } = lru(3);
    for (const k of ['a', 'b', 'c']) c.set(k, k, 1);
    c.get('a');
    c.set('d', 'd', 1);
    expect(gone).toEqual(['b']);
    expect(c.keys()).toEqual(['c', 'a', 'd']);
  });

  it('never lets go of the one on screen or the ones about to be shown', () => {
    const { c, gone } = lru(2);
    c.hold('a');
    c.set('a', 'a', 1);
    c.want(['b']);
    c.set('b', 'b', 1);
    c.set('c', 'c', 1);
    c.set('d', 'd', 1);
    expect(gone).toEqual(['c']);
    expect(c.has('a') && c.has('b')).toBe(true);
    // No longer wanted: it can go (the oldest one not on screen goes first).
    c.want([]);
    expect(c.keys()).toEqual(['a', 'd']);
    // Still held: 'd' makes room instead. Once unheld, 'a' is the oldest.
    c.set('e', 'e', 1);
    expect(c.keys()).toEqual(['a', 'e']);
    c.unhold('a');
    c.set('f', 'f', 1);
    expect(c.keys()).toEqual(['e', 'f']);
  });

  it('stays within the memory budget', () => {
    const { c, gone } = lru(10, 100);
    c.set('a', 'a', 60);
    c.set('b', 'b', 30);
    c.set('c', 'c', 30);
    expect(gone).toEqual(['a']);
    expect(c.total).toBe(60);
    // Replacing a value lets go of the old one.
    c.set('b', 'b2', 10);
    expect(gone).toEqual(['a', 'b']);
    expect(c.total).toBe(40);
  });

  it('clear and dropUnheld let go of everything (but the drawn one)', () => {
    const { c, gone } = lru(5);
    c.set('a', 'a', 1);
    c.set('b', 'b', 1);
    c.hold('b');
    c.dropUnheld();
    expect(gone).toEqual(['a']);
    c.clear();
    // The drawn one leaves the cache but is let go only once it is no longer drawn.
    expect(gone).toEqual(['a']);
    expect(c.total).toBe(0);
    c.unhold('b');
    expect(gone).toEqual(['a', 'b']);
  });

  it('decodes big pictures at about the size they are shown at', () => {
    const screen: ShownBox = { w: 2560, h: 1440, fit: 'contain' };
    const width = (size: { w: number; h: number }, box: ShownBox) => Math.round(size.w * (displayScale(size, box) ?? 1));
    // A portrait photo fits 1080 px wide: 1350 with the headroom, not the 2560 that would fill the screen.
    expect(width({ w: 3024, h: 4032 }, screen)).toBe(1350);
    // One of nine panels needs a third of that.
    expect(width({ w: 3024, h: 4032 }, { w: 853, h: 480, fit: 'contain' })).toBe(450);
    // "Fill": what fills it (2560 of 6000).
    expect(width({ w: 6000, h: 8000 }, { ...screen, fit: 'cover' })).toBe(2560);
    // Turned on its side, it fits like a landscape one.
    expect(width({ w: 3024, h: 4032 }, { ...screen, turned: true })).toBe(1800);
    // Never more than filling the box takes.
    expect(width({ w: 8000, h: 4500 }, screen)).toBe(2560);
    // Small (or barely bigger) pictures, and unknown sizes: as they are.
    expect(displayScale({ w: 1600, h: 1200 }, screen)).toBeNull();
    expect(displayScale({ w: 2800, h: 1600 }, screen)).toBeNull();
    expect(displayScale(null, screen)).toBeNull();
  });

  it('what was decoded for a box is big enough for it, in every fit', () => {
    for (const fit of ['contain', 'cover', 'original'] as const) {
      for (const turned of [false, true]) {
        for (const natural of [{ w: 8660, h: 5773 }, { w: 3024, h: 4032 }, { w: 20000, h: 2000 }, { w: 500, h: 9000 }]) {
          const box: ShownBox = { w: 1707, h: 961, fit, turned };
          const k = displayScale(natural, box);
          if (k != null) expect(bigEnough({ bmp: { width: Math.round(natural.w * k) }, natural, full: false }, box)).toBe(true);
        }
      }
    }
  });

  it('budget: an eighth of memory, between 256 MB and 1 GB', () => {
    expect(budgetBytes(8)).toBe(1024 * MB);
    expect(budgetBytes(4)).toBe(512 * MB);
    expect(budgetBytes(0.5)).toBe(256 * MB);
    expect(budgetBytes(undefined)).toBe(1024 * MB);
  });
});

describe('forgetting while a picture is on screen', () => {
  it('keeps the drawn picture until it is no longer drawn', () => {
    const gone: string[] = [];
    const c = new Lru<string>(8, 1e9, (v) => gone.push(v));
    c.set('a', 'A', 1);
    c.set('b', 'B', 1);
    c.hold('a');
    c.clear();
    expect(gone).toEqual(['B']);
    expect(c.has('a')).toBe(false);
    c.unhold('a');
    expect(gone).toEqual(['B', 'A']);
  });
});

// ---- two windows with the same picture ------------------------------------------------------

describe('sharing decoded pictures', () => {
  const size = { w: 4000, h: 3000 };
  const panel: ShownBox = { w: 400, h: 300, fit: 'contain' };
  const screen: ShownBox = { w: 2000, h: 1500, fit: 'contain' };
  /** Every bitmap made, and how often each was closed. */
  let made: { width: number; height: number; closed: number; close: () => void }[] = [];
  const engine = (real = size) => {
    made = [];
    vi.stubGlobal('fetch', async () => ({ ok: true, arrayBuffer: async () => new ArrayBuffer(8) }));
    vi.stubGlobal('createImageBitmap', async (_b: Blob, o?: { resizeWidth?: number }) => {
      const width = o?.resizeWidth ?? real.w;
      const b = { width, height: Math.round((width * real.h) / real.w), closed: 0, close: () => void (b.closed += 1) };
      made.push(b);
      return b;
    });
  };
  afterEach(() => {
    forgetPictures();
    vi.unstubAllGlobals();
  });

  it('forgotten while two wait for it: neither closes it under the other', async () => {
    engine();
    const letGo = [holdPicture('a'), holdPicture('a')];
    const both = [loadPicture('a', 'image', size, panel), loadPicture('a', 'image', size, panel)];
    forgetPictures(); // (a saved rotation elsewhere, just then)
    const [x, y] = (await Promise.all(both)) as Picture[];
    expect(x.bmp).toBe(y.bmp);
    letGo[0]();
    expect(made[0].closed).toBe(0);
    letGo[1]();
    expect(made.map((b) => b.closed)).toEqual([1]);
  });

  it("a panel's small copy is not enough for the whole screen, and stays while the panel draws it", async () => {
    engine();
    const panelDone = holdPicture('a');
    const small = (await loadPicture('a', 'image', size, panel)) as Picture;
    expect(small.bmp.width).toBe(400);
    const viewerDone = holdPicture('a');
    const big = (await loadPicture('a', 'image', size, screen)) as Picture;
    expect(big.bmp.width).toBe(2000); // (4:3 in a 4:3 box: filling it takes no more)
    expect(made.map((b) => b.closed)).toEqual([0, 0]);
    // The big one does for the panel too.
    expect(await loadPicture('a', 'image', size, panel)).toBe(big);
    viewerDone();
    expect(made[0].closed).toBe(0);
    panelDone();
    expect(made.map((b) => b.closed)).toEqual([1, 0]);
  });

  it('the 3D drawing and its models use what is in memory instead of fetching it again', async () => {
    engine();
    vi.stubGlobal('OffscreenCanvas', class {
      constructor(public w: number, public h: number) {}
      getContext() {
        return { drawImage() {}, getImageData: (_x: number, _y: number, w: number, h: number) => ({ data: new Uint8ClampedArray(w * h * 4) }) };
      }
    });
    let fetched = 0;
    vi.stubGlobal('fetch', async () => ((fetched += 1), { ok: true, arrayBuffer: async () => new ArrayBuffer(8) }));
    const done = holdPicture('a');
    // (Asked for while the picture itself is still on its way: it waits for that.)
    const coming = loadPicture('a', 'image', size, screen);
    const early = pixelsOffThread('a', 518, 518, true);
    const pic = (await coming) as Picture; // a copy of 2000 px, the file beside it
    expect((await early)?.w).toBeGreaterThan(0);
    expect([pic.bmp.width, pic.full, fetched]).toEqual([2000, false, 1]);
    await pixelsOffThread('a', 518, 518, true);
    await bitmapOffThread('a', 1600, 1200);
    expect(fetched).toBe(1);
    expect(pic.bytes?.byteLength).toBe(8); // (its own bytes were not lent away)
    expect(made[0].closed).toBe(0);
    await pixelsOffThread('b', 518, 518, true); // not in memory
    expect(fetched).toBe(2);
    // The decoded copy itself: for a model that wants half as much or less, never for the drawing (softer).
    expect(decodedFor('a', 518, 518, true)).toBe(pic.bmp);
    expect(decodedFor('a', 1024, 1024, true)).toBeNull();
    expect(decodedFor('a', 1600, 1200, false)).toBeNull();
    // The whole picture gives the very same pixels as the file.
    const small = { w: 900, h: 600 };
    engine(small);
    const whole = (await loadPicture('c', 'image', small, screen)) as Picture;
    expect([whole.full, decodedFor('c', 800, 533, false)]).toEqual([true, whole.bmp]);
    done();
  });

  it('asked for by a small and a big window at once: the big one gets enough', async () => {
    engine();
    const [, big] = (await Promise.all([loadPicture('a', 'image', size, panel), loadPicture('a', 'image', size, screen)])) as Picture[];
    expect(bigEnough(big, screen)).toBe(true);
  });

  it('a size given the wrong way round still comes out sharp', async () => {
    engine({ w: 8000, h: 3000 });
    const p = (await loadPicture('a', 'image', { w: 3000, h: 8000 }, screen)) as Picture;
    expect(p.natural).toEqual({ w: 8000, h: 3000 });
    expect(bigEnough(p, screen)).toBe(true);
  });

  it('an engine that counts the width before turning the picture upright: still sharp, not decoded over and over', async () => {
    // Stored lying down (4032 × 3024), shown upright: asking for a width gives that height.
    engine({ w: 3024, h: 4032 });
    const upright = globalThis.createImageBitmap;
    vi.stubGlobal('createImageBitmap', (b: Blob, o?: { resizeWidth?: number }) => upright(b, o?.resizeWidth ? { resizeWidth: Math.round((o.resizeWidth * 3024) / 4032) } : undefined));
    const box: ShownBox = { w: 2560, h: 1440, fit: 'contain' };
    const p = (await loadPicture('a', 'image', { w: 3024, h: 4032 }, box)) as Picture;
    expect(p.full).toBe(false);
    expect(bigEnough(p, box)).toBe(true);
    expect(made.map((b) => b.closed)).toEqual([1, 0]);
    // Kept as it is: the next time nothing is decoded.
    expect(await loadPicture('a', 'image', { w: 3024, h: 4032 }, box)).toBe(p);
    expect(made).toHaveLength(2);
  });

  it('pictures pointed at in the grid: the last four stay, and go after a minute without a viewer', async () => {
    vi.useFakeTimers();
    try {
      engine();
      const point = async (src: string) => {
        preloadHovered({ src, kind: 'image', size });
        await vi.advanceTimersByTimeAsync(300);
      };
      const kept = () => ['v', 'a', 'b', 'c', 'd', 'e', 'f'].filter((s) => cachedPicture(s)).join('');
      const close = viewerOpened();
      await loadPicture('v', 'image', size, screen);
      close();
      for (const s of ['a', 'b', 'c', 'd', 'e']) await point(s);
      expect(kept()).toBe('vbcde');
      // Still pointing at others then: what the viewer left goes all the same.
      await vi.advanceTimersByTimeAsync(50_000);
      await point('f');
      await vi.advanceTimersByTimeAsync(10_000);
      expect(kept()).toBe('cdef');
      await vi.advanceTimersByTimeAsync(120_000);
      expect(kept()).toBe('');
      expect(made.every((b) => b.closed === 1)).toBe(true);
      // One that is opened stays while the viewer is.
      await point('a');
      const shut = viewerOpened();
      await vi.advanceTimersByTimeAsync(120_000);
      expect(kept()).toBe('a');
      shut();
    } finally {
      vi.useRealTimers();
    }
  });

  it('the whole picture can be asked for again after it failed once', async () => {
    engine();
    const p = (await loadPicture('a', 'image', size, panel)) as Picture;
    const decode = globalThis.createImageBitmap;
    vi.stubGlobal('createImageBitmap', async () => {
      throw new Error('no memory');
    });
    await expect(fullPicture(p)).rejects.toThrow('no memory');
    vi.stubGlobal('createImageBitmap', decode);
    expect((await fullPicture(p))?.width).toBe(4000);
  });
});
