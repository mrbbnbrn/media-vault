import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { api, mediaUrl } from './api';
import { notePictures } from './derived';
import { forgetScenes, hasScene, isScene, makeScene, savedScene, STAY_MS, whenStayed } from './splat';
import * as pictures from './picturecache';
import { MOVING_SCALE, splatBox } from './splatdraw';

function scene(n: number): Uint8Array {
  const b = new Uint8Array(32 + n * 20);
  b.set([0x4d, 0x56, 0x47, 0x31]);
  new DataView(b.buffer).setUint32(4, n, true);
  return b;
}
const stay = () => new AbortController().signal;
const nothing = () => {};

describe('Real 3D (SHARP)', () => {
  let have: { mockResolvedValue: (v: number[]) => unknown };
  let put: ReturnType<typeof vi.fn>;
  beforeEach(() => {
    vi.spyOn(api, 'sharpInfo').mockResolvedValue({ available: true, installed: true, problem: null, folder: '', side: 4 });
    vi.spyOn(pictures, 'pixelsOffThread').mockResolvedValue({ data: new Uint8ClampedArray(64), w: 4, h: 4 });
    vi.spyOn(api, 'sharpCancel').mockResolvedValue(undefined);
    have = vi.spyOn(api, 'derivedHave') as never;
    have.mockResolvedValue([]);
    put = vi.spyOn(api, 'derivedPut').mockResolvedValue(undefined as never) as never;
  });
  afterEach(() => {
    forgetScenes();
    vi.restoreAllMocks();
    vi.useRealTimers();
  });

  it('knows a whole scene from a broken one', () => {
    expect(isScene(scene(3))).toBe(true);
    expect(isScene(scene(3).subarray(0, 80))).toBe(false);
    expect(isScene(scene(0))).toBe(false);
    expect(isScene(new Uint8Array(100))).toBe(false);
    expect(isScene(null)).toBe(false);
  });

  it('works one out at a time, only for the picture you are still on, and keeps it', async () => {
    let busy = 0;
    let most = 0;
    let runs = 0;
    vi.spyOn(api, 'sharpEstimate').mockImplementation(async () => {
      runs++;
      most = Math.max(most, ++busy);
      await new Promise((r) => setTimeout(r, 15));
      busy--;
      return scene(2);
    });
    const left = new AbortController();
    const a = makeScene('a', stay(), nothing);
    const b = makeScene('b', left.signal, nothing);
    const c = makeScene('c', stay(), nothing);
    left.abort(); // gone on from b before its turn
    expect(await a).toHaveLength(72);
    expect(await b).toBeNull();
    expect(await c).toHaveLength(72);
    expect([runs, most]).toEqual([2, 1]);
    // It never reached the graphics card, so there is nothing to call off there.
    expect(api.sharpCancel).not.toHaveBeenCalled();
    expect(await savedScene('a')).toHaveLength(72);
    expect(await savedScene('b')).toBeNull();
    expect(runs).toBe(2);
  });

  it('leaving the picture calls the run off, and that is no failure', async () => {
    const left = new AbortController();
    let fail: (e: Error) => void = () => {};
    let job = 0;
    vi.spyOn(api, 'sharpEstimate').mockImplementation((j) => new Promise((_, no) => ((job = j), (fail = no))));
    const got = makeScene('a', left.signal, nothing);
    await vi.waitFor(() => expect(job).toBeGreaterThan(0));
    left.abort();
    expect(api.sharpCancel).toHaveBeenCalledExactlyOnceWith(job);
    fail(new Error('SHARP was stopped.'));
    expect(await got).toBeNull();
    // Done when you leave: nothing to call off any more.
    const later = new AbortController();
    vi.mocked(api.sharpEstimate).mockResolvedValue(scene(1));
    expect(await makeScene('b', later.signal, nothing)).toHaveLength(52);
    later.abort();
    expect(api.sharpCancel).toHaveBeenCalledTimes(1);
  });

  it('a saved one is there at once, asked for once, and one just made counts as saved', async () => {
    notePictures([5, 6].map((id) => ({ kind: 'image', src: mediaUrl(id), itemId: id })));
    have.mockResolvedValue([5]);
    vi.spyOn(api, 'derivedGet').mockResolvedValue(scene(3) as never);
    vi.spyOn(api, 'sharpEstimate').mockResolvedValue(scene(1));
    expect([await hasScene(mediaUrl(5)), await hasScene(mediaUrl(6)), await hasScene('x')]).toEqual([true, false, false]);
    expect(await savedScene(mediaUrl(6))).toBeNull();
    expect(api.derivedGet).not.toHaveBeenCalled();
    expect(await savedScene(mediaUrl(5))).toHaveLength(92);
    await makeScene(mediaUrl(6), stay(), nothing);
    await vi.waitFor(() => expect(put).toHaveBeenCalledTimes(1));
    await makeScene('y', stay(), nothing);
    await makeScene('z', stay(), nothing); // (only two stay in memory)
    expect(await hasScene(mediaUrl(6))).toBe(true);
    expect(api.derivedHave).toHaveBeenCalledTimes(1);
  });

  it('starts only after you stayed a while and nothing else is going on', async () => {
    vi.useFakeTimers();
    let busy = false;
    let go: boolean | null = null;
    void whenStayed(stay(), () => busy).then((x) => (go = x));
    await vi.advanceTimersByTimeAsync(STAY_MS - 500);
    busy = true; // a video in another window, or depth work
    await vi.advanceTimersByTimeAsync(20_000);
    expect(go).toBeNull();
    busy = false;
    await vi.advanceTimersByTimeAsync(500);
    expect(go).toBe(true);
    const left = new AbortController();
    void whenStayed(left.signal, () => false).then((x) => (go = x));
    left.abort();
    await vi.advanceTimersByTimeAsync(500);
    expect(go).toBe(false);
  });

  it('drawn with fewer pixels while it moves, it lies in the same place', () => {
    const box = { left: 100, top: 50, width: 1000, height: 700 };
    const full = splatBox(1200, 800, box, 1.5);
    expect(full).toEqual({ W: 1800, H: 1200, x: 150, y: 1200 - 75 - 1050, w: 1500, h: 1050 });
    const less = splatBox(1200, 800, box, 1.5 * MOVING_SCALE);
    expect((less.W * less.H) / (full.W * full.H)).toBeCloseTo(0.49, 2);
    for (const k of ['x', 'w'] as const) expect(Math.abs(less[k] / less.W - full[k] / full.W) * 1800).toBeLessThan(1);
    for (const k of ['y', 'h'] as const) expect(Math.abs(less[k] / less.H - full[k] / full.H) * 1200).toBeLessThan(1);
  });

  it('a failed one does not hold up the next', async () => {
    vi.spyOn(api, 'sharpEstimate').mockRejectedValueOnce(new Error('no room')).mockResolvedValue(scene(1));
    await expect(makeScene('x', stay(), nothing)).rejects.toThrow('no room');
    expect(await makeScene('y', stay(), nothing)).toHaveLength(52);
  });
});
