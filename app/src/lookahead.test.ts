// The next pictures' 3D: only saved maps while something plays, nothing more once the viewer is gone,
// and preparing in the background waits while something that moves is being watched.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { api, mediaUrl, type DepthMap } from './api';
import { PREVIEWS_WATCHED_MS, setShowing, setVideoPlaying, watching } from './bgpace';
import { noteInputForTest, resetCalm } from './calm';
import { applyDepthSetup, depthAhead, depthOf, depthWanted, forgetDepth, setDepthCompute } from './depth';
import { notePictures } from './derived';
import { jobList } from './jobs';
import { noteItemsChanged } from './media';
import { MovingShown } from './movingshown';
import { IDLE_MS, prepareItems, rebuildState, startIdlePrepare, stopAhead, stopRebuild, wants3d } from './prepare';
import { setSubjectCompute, setSubjectSetupForTests, subjectAhead, subjectOf, subjectSaved, subjectWanted } from './subject';

const map = (): DepthMap => ({ w: 1, h: 1, data: new Uint8Array([9]) });
const src = (id: number) => mediaUrl(id);
const wait = (ms = 0) => new Promise((r) => setTimeout(r, ms));
/** The items whose map is saved. */
let saved: Set<number>;
let made: number[];
const idOf = (s: string) => [1, 2, 3, 4, 5].find((i) => src(i) === s)!;
let slow: Promise<void> | null;

beforeEach(() => {
  saved = new Set();
  made = [];
  slow = null;
  notePictures([1, 2, 3, 4, 5].map((id) => ({ kind: 'image', src: src(id), itemId: id })));
  applyDepthSetup({ model: 'v2-small', side: 518, detail: 'standard' });
  setSubjectSetupForTests({ model: 'birefnet', side: 1024 });
  const work = async (s: string) => {
    made.push(idOf(s));
    if (slow) await slow;
    return map();
  };
  setDepthCompute(work);
  setSubjectCompute(work);
  // (As api.ts parseDepth reads it: "MVD1", width, height, the bytes.)
  vi.spyOn(api, 'derivedGet').mockImplementation(async (id) => {
    if (!saved.has(id)) return null;
    const { mapBytes } = await import('./api');
    return new Uint8Array(mapBytes(map())) as never;
  });
  vi.spyOn(api, 'derivedPut').mockResolvedValue(undefined as never);
  vi.spyOn(api, 'derivedHave').mockResolvedValue([]);
  vi.spyOn(api, 'mayPrepareQuietly').mockResolvedValue(true);
});
afterEach(() => {
  stopAhead();
  setDepthCompute(null);
  setSubjectCompute(null);
  setSubjectSetupForTests(null);
  forgetDepth();
  applyDepthSetup(null);
  vi.restoreAllMocks();
  vi.useRealTimers();
  expect(watching()).toBe(false); // (every test gives back what it said)
});

describe('the next pictures', () => {
  it('what was asked for a picture that was left, or by a viewer that closed, is dropped; what preparing asked for is not', async () => {
    let go = () => {};
    slow = new Promise((r) => (go = r));
    void depthOf(src(1), true); // running
    void subjectOf(src(1), true);
    await wait(5);
    const left = [depthOf(src(2), false, undefined, true), subjectOf(src(2), false, undefined, true), depthOf(src(3), false, undefined, true)];
    const kept = depthOf(src(4));
    stopAhead();
    expect(await Promise.all(left)).toEqual([null, null, null]);
    go();
    await kept;
    await wait(20);
    expect([...new Set(made)].sort()).toEqual([1, 4]);
  });

  it('while a video or a GIF plays only saved maps are fetched, nothing is worked out', async () => {
    saved.add(2);
    depthAhead([src(1), src(2)], 3, true);
    subjectAhead([src(1), src(2)], 3, true);
    await wait(20);
    expect(made).toEqual([]);
    expect([depthWanted(), subjectWanted(), wants3d()]).toEqual([false, false, false]);
    // The picture comes on screen: worked out like any other.
    expect(await depthOf(src(1), true)).toMatchObject({ w: 1 });
    expect(await subjectOf(src(1), true)).toMatchObject({ w: 1 });
    expect(made).toEqual([1, 1]);
    // The saved one is in memory by now.
    vi.mocked(api.derivedGet).mockClear();
    await depthOf(src(2), true);
    expect(api.derivedGet).not.toHaveBeenCalled();
  });

  it('a video in another window counts too, and one asked for meanwhile is worked out after all', async () => {
    setVideoPlaying(true);
    try {
      depthAhead([src(1), src(2)], 3);
      const now = depthOf(src(1), true); // on screen before its turn came
      await now;
      await wait(20);
      expect(made).toEqual([1]);
    } finally {
      setVideoPlaying(false);
    }
    depthAhead([src(2)], 3);
    await wait(20);
    expect(made).toEqual([1, 2]);
  });

  it('the viewer closed: what has not begun is dropped, but not what a job is waiting for', async () => {
    let go = () => {};
    slow = new Promise<void>((r) => (go = r));
    depthAhead([src(1), src(2), src(3)], 3);
    const job = depthOf(src(3)); // preparing asks for this one
    await wait(5);
    expect([made, depthWanted()]).toEqual([[1], true]);
    stopAhead();
    go();
    expect(await job).toMatchObject({ w: 1 });
    await wait(20);
    expect(made).toEqual([1, 3]);
    expect(wants3d()).toBe(false);
  });

  it('an outline that would come too late is only looked up', async () => {
    saved.add(4);
    expect(await subjectSaved(src(4))).toMatchObject({ w: 1 });
    expect(await subjectSaved(src(5))).toBeNull();
    expect(made).toEqual([]);
    // Not remembered as "has none": with more time it is worked out.
    expect(await subjectOf(src(5), true)).toMatchObject({ w: 1 });
  });
});

describe('preparing while something moves on screen', () => {
  it('waits, says so, and Stop still works at once', async () => {
    vi.spyOn(api, 'depthModels').mockResolvedValue([{ id: 'v2-small', name: 'Fast', installed: true, problem: null }] as never);
    vi.spyOn(api, 'subjectModels').mockResolvedValue([]);
    vi.spyOn(api, 'depthInfo').mockResolvedValue({ available: true, problem: null, folder: null, device: 'gpu', deviceKnown: true, sharedRuntime: false, model: 'v2-small', inputSide: 518 });
    setShowing(true);
    prepareItems([1, 2], 'two pictures');
    await vi.waitFor(() => expect(rebuildState().note).toBe('Now waiting while something plays.'), 4000);
    expect(jobList().find((j) => j.id === 'prepare-3d')!.detail).toContain('waiting while something plays');
    // The picture on screen (it may be what moves) doesn't wait for that.
    await depthOf(src(5), true);
    expect(made).toEqual([5]);
    setShowing(false);
    await vi.waitFor(() => expect(rebuildState().running).toBe(false), 4000);
    expect(made).toEqual([5, 1, 2]);
    expect(rebuildState().note).toMatch(/^Done/);
    setShowing(true);
    prepareItems([3], 'another');
    await vi.waitFor(() => expect(rebuildState().note).toBe('Now waiting while something plays.'), 4000);
    stopRebuild();
    await vi.waitFor(() => expect(rebuildState().running).toBe(false), 1500);
    setShowing(false);
    expect(made).toEqual([5, 1, 2]);
  }, 20_000);

  it('preparing while idle waits too', async () => {
    vi.useFakeTimers({ now: 5_000_000 });
    vi.stubGlobal('window', { addEventListener() {}, removeEventListener() {}, setInterval, clearInterval });
    setShowing(true);
    const stop = startIdlePrepare(() => [src(1)], { depth: true, subject: false });
    await vi.advanceTimersByTimeAsync(IDLE_MS * 3);
    expect(made).toEqual([]);
    setShowing(false);
    await vi.advanceTimersByTimeAsync(3000);
    expect(made).toEqual([1]);
    stop();
    vi.unstubAllGlobals();
    noteItemsChanged(true);
  });
});

describe('a picture that moves by itself', () => {
  it('counts once however often it says so, and is given back when it stops, twice or not', () => {
    vi.useFakeTimers();
    resetCalm();
    noteInputForTest();
    const [a, b] = [new MovingShown(), new MovingShown()];
    a.set(true);
    a.set(true);
    b.set(true); // (two pictures crossfading)
    expect(watching()).toBe(true);
    a.set(false);
    a.set(false);
    expect(watching()).toBe(true);
    b.set(false);
    expect(watching()).toBe(false);
  });

  it('left open for the night it no longer holds background work up, until somebody is back', () => {
    vi.useFakeTimers();
    resetCalm();
    noteInputForTest();
    const a = new MovingShown();
    a.set(true);
    vi.advanceTimersByTime(PREVIEWS_WATCHED_MS - 120_000);
    expect(watching()).toBe(true);
    vi.advanceTimersByTime(240_000);
    expect(watching()).toBe(false);
    noteInputForTest();
    vi.advanceTimersByTime(60_000);
    expect(watching()).toBe(true);
    a.set(false);
    expect(watching()).toBe(false);
    resetCalm();
  });
});
