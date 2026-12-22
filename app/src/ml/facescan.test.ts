// The window's side of the face scan with a pretend backend: asking ends a
// pause, the ring's row, and a loop that survives an error.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const calls = vi.hoisted(() => ({ list: [] as string[], queued: 12, waiting: 12, needed: [] as (() => Promise<unknown[]>)[], lock: null as null | (() => void) }));
vi.mock('../api', async (real) => {
  const scan = () => ({
    waiting: calls.waiting, asked: calls.waiting, askedLeft: calls.waiting, folders: [3], singleItems: false, done: 0, faces: 0, failed: 0,
    secondsLeft: null, hold: null, device: 'cpu', problem: null,
  });
  const note = (name: string, answer: unknown) => (...a: unknown[]) => {
    calls.list.push(`${name}${a.length ? ` ${JSON.stringify(a[0])}` : ''}`);
    return Promise.resolve(answer);
  };
  return {
    ...(await real<typeof import('../api')>()),
    onLocked: (cb: () => void) => {
      calls.lock = cb;
      return Promise.resolve(() => {});
    },
    api: {
      facesQueue: (r: unknown) => note('queue', calls.queued)(r),
      facesEngine: () => Promise.resolve({ native: { available: true, device: 'cpu' }, active: 'buffalo_l', upgradeLeft: 0, upgraded: 0 }),
      facesUpgrade: () => Promise.resolve(0),
      facesNeeded: () => {
        calls.list.push('needed');
        return (calls.needed.shift() ?? (() => Promise.resolve([])))();
      },
      facesOffFolders: () => Promise.resolve([]),
      facesStop: note('stop', 928),
      analyseKick: note('kick', null),
      analyseStatus: () => Promise.resolve({ scan: scan() }),
      saveConfig: (c: unknown) => Promise.resolve(c),
      setUserBusy: () => Promise.resolve(),
    },
  };
});

import { backgroundPaused, setBackgroundPaused } from '../bgpace';
import { noteFolders } from '../folderbus';
import { clearJobs, jobList } from '../jobs';
import { askFaceScan, engineProblem, faceScanPaused, faceScanWhen, followFaceScanPause, kickFaceScanner, NO_FACE_PACK, noteFaceScan, noteFaceScanDone, setFaceScanPaused, setFaceScanWhen, startFaceScanner, stopFaceSearch } from './facescan';
import type { FaceScan } from '../api';

const scan = (p: Partial<FaceScan> = {}): FaceScan => ({
  waiting: 928, asked: 1240, askedLeft: 928, folders: [3], singleItems: false, done: 312, faces: 48, failed: 0, secondsLeft: 130, hold: null, device: 'gpu', problem: null, ...p,
});
const row = () => jobList().find((j) => j.id === 'faces' && !j.endedAt);

beforeEach(() => {
  vi.useFakeTimers();
  calls.list = [];
  calls.queued = 12;
  calls.waiting = 12;
  calls.needed = [];
  clearJobs();
  followFaceScanPause(false, false);
  setBackgroundPaused(false);
});
afterEach(() => {
  noteFaceScan(null);
  vi.clearAllTimers();
  vi.useRealTimers();
});

describe('asking for a scan', () => {
  it('ends both pauses, then starts the scanners', async () => {
    setFaceScanPaused(true);
    setBackgroundPaused(true);
    calls.list = [];
    expect(await askFaceScan({ folder: 3 }, '“X”')).toBe(12);
    expect([faceScanPaused(), backgroundPaused()]).toEqual([false, false]);
    expect(calls.list[0]).toBe('queue {"folder":3}');
    expect(calls.list).toContain('kick');
  });

  it('a pause stays when there was nothing to scan', async () => {
    setFaceScanPaused(true);
    calls.queued = 0;
    await askFaceScan({ folder: 3 }, '“X”');
    expect(faceScanPaused()).toBe(true);
  });

  it('when to scan: always, away or paused, and Carry on goes back to what it was', () => {
    setFaceScanWhen('away');
    expect(faceScanWhen()).toBe('away');
    setFaceScanPaused(true);
    expect(faceScanWhen()).toBe('paused');
    setFaceScanPaused(false);
    expect(faceScanWhen()).toBe('away');
    setFaceScanWhen('always');
    expect(faceScanWhen()).toBe('always');
  });
});

describe('why faces can’t be looked for', () => {
  it('a missing download and a model that can’t start are told apart', () => {
    expect(engineProblem({ available: true, problem: null })).toBeNull();
    expect(engineProblem({ available: false, problem: "The face recognition pack isn't installed." })).toBe(NO_FACE_PACK);
    expect(engineProblem({ available: false, problem: 'The face recognition pack is incomplete (a model is missing).' })).toContain('a model is missing');
    expect(engineProblem({ available: false, problem: 'The models could not start.' })).toBe('The models could not start.');
  });
});

describe('the row in the ring', () => {
  it('shows the folder, how far it is, and Pause; paused it waits and offers Carry on', () => {
    noteFolders([{ id: 3, name: 'Holiday', person: false }]);
    noteFaceScan(scan());
    expect(row()).toMatchObject({ label: 'Scanning faces in “Holiday”', done: 312, total: 1240, left: 130, held: null, act: { label: 'Pause' } });
    noteFaceScan(scan({ hold: 'paused' }));
    expect(row()).toMatchObject({ label: 'Face scan', act: { label: 'Carry on' } });
    expect(row()!.held).toContain('paused');
    expect(row()!.left).toBeNull();
  });

  it('ends with what was found; without news it goes by itself', () => {
    noteFaceScan(scan());
    noteFaceScanDone({ asked: true, folders: [3], singleItems: false, items: 5, faces: 2, failed: 0, seconds: 3, device: 'gpu', waiting: 0 });
    expect(row()).toBeUndefined();
    noteFaceScan(scan({ waiting: 4, askedLeft: 4, asked: 4 }));
    expect(row()).toBeDefined();
    noteFaceScan(scan({ waiting: 0, askedLeft: 0 }));
    expect(row(), 'a moment for "faces-scan-done"').toBeDefined();
    vi.advanceTimersByTime(6000);
    expect(row()).toBeUndefined();
  });

  it('Stop empties the queue and ends a pause', async () => {
    setFaceScanPaused(true);
    noteFaceScan(scan({ hold: 'paused' }));
    calls.waiting = 0;
    expect(await stopFaceSearch()).toBe(928);
    expect(faceScanPaused()).toBe(false);
    expect(row()).toBeUndefined();
  });
});

describe('the window’s own loop', () => {
  it('goes on after the library couldn’t be read once', async () => {
    calls.needed = [() => Promise.reject(new Error('busy')), () => Promise.resolve([])];
    const stop = startFaceScanner();
    await vi.advanceTimersByTimeAsync(100);
    expect(calls.list.filter((c) => c === 'needed')).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(11_000);
    expect(calls.list.filter((c) => c === 'needed')).toHaveLength(2);
    stop();
  });

  const asked = () => calls.list.filter((c) => c === 'needed').length;

  it('a picture left to it by the app’s own pass is looked for within seconds, not after a minute', async () => {
    const stop = startFaceScanner();
    await vi.advanceTimersByTimeAsync(100);
    expect(asked()).toBe(1);
    // Nothing waits: no need to ask often.
    await vi.advanceTimersByTimeAsync(30_000);
    expect(asked()).toBe(1);
    noteFaceScan(scan({ asked: 1240, askedLeft: 1, waiting: 1 }));
    kickFaceScanner();
    await vi.advanceTimersByTimeAsync(100);
    expect(asked()).toBe(2);
    await vi.advanceTimersByTimeAsync(5100);
    expect(asked()).toBe(3);
    stop();
  });

  it('asking for a scan while it is just looking for work isn’t lost', async () => {
    let answer = (_: unknown[]) => {};
    calls.needed = [() => new Promise<unknown[]>((r) => (answer = r))];
    const stop = startFaceScanner();
    await vi.advanceTimersByTimeAsync(100);
    expect(asked()).toBe(1);
    kickFaceScanner(); // a folder of videos was asked for; the answer on its way is from before
    answer([]);
    await vi.advanceTimersByTimeAsync(100);
    expect(asked()).toBe(2);
    // Only once, then it sleeps.
    await vi.advanceTimersByTimeAsync(3000);
    expect(asked()).toBe(2);
    stop();
  });

  it('can be stopped and started again (the vault locked and opened)', async () => {
    const first = startFaceScanner();
    expect(startFaceScanner()).toBe(first);
    first();
    const second = startFaceScanner();
    expect(second).not.toBe(first);
    first(); // the old one's clean-up, late: the new one keeps running
    expect(startFaceScanner()).toBe(second);
    second();
  });
});
