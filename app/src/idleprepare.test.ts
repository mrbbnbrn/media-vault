// Preparing 3D while nobody touches anything: what it asks, what it leaves alone, when it stops.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { api, mediaUrl, type DepthMap } from './api';
import { setBackgroundPaused } from './bgpace';
import { applyDepthSetup, forgetDepth, setDepthCompute } from './depth';
import { notePictures } from './derived';
import { noteItemsChanged } from './media';
import { IDLE_MS, startIdlePrepare } from './prepare';

const map: DepthMap = { w: 2, h: 1, data: new Uint8Array([1, 2]) };
let input: Map<string, () => void>;
let made: string[];
let have: { mockResolvedValue: (v: never) => unknown };
const srcs = Array.from({ length: 6 }, (_, i) => mediaUrl(i + 1));
const idOf = (src: string) => srcs.indexOf(src) + 1;

beforeEach(() => {
  vi.useFakeTimers({ now: 1_000_000 });
  input = new Map();
  made = [];
  vi.stubGlobal('window', {
    addEventListener: (e: string, f: () => void) => input.set(e, f),
    removeEventListener: (e: string) => input.delete(e),
    setInterval: (f: () => void, ms: number) => setInterval(f, ms),
    clearInterval: (t: ReturnType<typeof setInterval>) => clearInterval(t),
  });
  applyDepthSetup({ model: 'v2-small', side: 518, detail: 'standard' });
  notePictures(srcs.map((src, i) => ({ kind: 'image', src, itemId: i + 1 })));
  // 2 and 4 are saved already.
  have = vi.spyOn(api, 'derivedHave');
  have.mockResolvedValue([2, 4] as never);
  vi.spyOn(api, 'derivedGet').mockResolvedValue(null);
  vi.spyOn(api, 'mayPrepareQuietly').mockResolvedValue(true);
  vi.spyOn(api, 'derivedPut').mockResolvedValue(undefined as never);
  setDepthCompute(async (src) => {
    await new Promise((r) => setTimeout(r, 1000));
    made.push(String(idOf(src)));
    return { ...map };
  });
});
afterEach(() => {
  noteItemsChanged(true); // (forgets what this one prepared)
  setBackgroundPaused(false);
  setDepthCompute(null);
  forgetDepth();
  applyDepthSetup(null);
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe('preparing 3D while idle', () => {
  it('asks once what is saved, skips it without reading it, and stops as soon as there is input', async () => {
    const stop = startIdlePrepare(() => srcs, { depth: true, subject: false });
    await vi.advanceTimersByTimeAsync(IDLE_MS - 1000);
    expect(made).toEqual([]);
    await vi.advanceTimersByTimeAsync(3500);
    expect(made.length).toBeGreaterThan(0);
    input.get('pointermove')!();
    const then = made.length;
    await vi.advanceTimersByTimeAsync(10_000);
    // The one under way ends, nothing new starts.
    expect(made.length).toBeLessThanOrEqual(then + 1);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(made).toEqual(['1', '3', '5', '6']);
    expect(have).toHaveBeenCalledTimes(1);
    expect(vi.mocked(api.derivedGet).mock.calls.map((c) => c[0])).toEqual([1, 3, 5, 6]);
    stop();
    expect(input.size).toBe(0);
  });

  it('waits while something plays or background work is paused', async () => {
    let playing = true;
    const stop = startIdlePrepare(() => srcs, { depth: true, subject: false }, () => playing);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(made).toEqual([]);
    playing = false;
    setBackgroundPaused(true);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(made).toEqual([]);
    setBackgroundPaused(false);
    await vi.advanceTimersByTimeAsync(20_000);
    expect(made).toEqual(['1', '3', '5', '6']);
    stop();
  });

  it('leaves the computer alone while somebody works in another program, or that one needs the card', async () => {
    const free = vi.mocked(api.mayPrepareQuietly).mockResolvedValue(false);
    const stop = startIdlePrepare(() => srcs, { depth: true, subject: false });
    await vi.advanceTimersByTimeAsync(5 * 60_000);
    expect(made).toEqual([]);
    // (Asked now and then, not every second.)
    expect(free.mock.calls.length).toBeLessThan(65);
    free.mockResolvedValue(true);
    await vi.advanceTimersByTimeAsync(6500);
    expect(made).toEqual(['1']);
    // Back at work in the other program: no more after the one under way.
    free.mockResolvedValue(false);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(made.length).toBeLessThanOrEqual(2);
    stop();
  });

  it('stops when nothing can be saved', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    setDepthCompute(async (src) => {
      made.push(String(idOf(src)));
      return { ...map };
    });
    vi.mocked(api.derivedPut).mockRejectedValue(new Error('There is not enough space on the disk. (os error 112)'));
    const stop = startIdlePrepare(() => srcs, { depth: true, subject: false });
    await vi.advanceTimersByTimeAsync(IDLE_MS + 30_000);
    expect(made).toEqual(['1']);
    stop();
  });

  it('a picture that was turned, or another vault with the same numbers, counts as not done', async () => {
    const stop = startIdlePrepare(() => srcs, { depth: true, subject: false });
    await vi.advanceTimersByTimeAsync(IDLE_MS + 8000);
    expect(made).toEqual(['1', '3', '5', '6']);
    have.mockResolvedValue([1, 2, 3, 4, 5] as never);
    noteItemsChanged(true);
    notePictures(srcs.map((src, i) => ({ kind: 'image', src, itemId: i + 1 })));
    await vi.advanceTimersByTimeAsync(70_000);
    expect(made).toEqual(['1', '3', '5', '6', '6']);
    stop();
  });

  it('one that keeps failing is tried a few times, not for ever', async () => {
    let calls = 0;
    setDepthCompute(async () => {
      calls++;
      throw new Error('the graphics card is full');
    });
    have.mockResolvedValue([1, 2, 3, 4, 5] as never);
    const stop = startIdlePrepare(() => srcs, { depth: true, subject: false });
    await vi.advanceTimersByTimeAsync(20 * 60_000);
    expect(calls).toBeGreaterThanOrEqual(1);
    expect(calls).toBeLessThanOrEqual(3);
    stop();
  });
});
