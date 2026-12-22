import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const told: boolean[] = [];
const awake: boolean[] = [];
vi.mock('./api', () => ({ api: { closeWork: async (on: boolean) => void told.push(on), keepAwake: async (on: boolean) => void awake.push(on), setUserBusy: async () => {}, lock: async () => null }, inTauri: false, onEvent: async () => () => {}, onLocked: async () => () => {} }));

import { askedVideo, startOnItsOwn, untilDone } from './asked3d';
import { setBackgroundPaused } from './bgpace';
import { beginJob, clearJobs, endJob, updateJob } from './jobs';
import { longJobs, requestLock, setLockAsker, watchForClose } from './keepopen';

const start = (id: string, label = id) => beginJob({ id, label, long: true });
let off: () => void = () => {};
beforeEach(() => {
  clearJobs();
  told.length = 0;
  awake.length = 0;
  off = watchForClose();
});
afterEach(() => off());

describe('what asks before the window closes', () => {
  it('is everything you started, with what becomes of it', () => {
    for (const id of ['import-3', 'transfer-receive', 'export', 'share', 'copy', 'once', 'transfer-send', 'convert', 'storage', 'check', 'video3d', 'prepare-3d', 'encryption']) start(id);
    expect(longJobs().map((j) => j.id)).toHaveLength(13);
    for (const j of longJobs()) expect(j.after.length, j.id).toBeGreaterThan(20);
    expect(longJobs().find((j) => j.id === 'video3d')!.after).toContain('goes on by itself');
    expect(longJobs().find((j) => j.id === 'import-3')!.after).toContain("isn't added");
    expect(longJobs().find((j) => j.id === 'transfer-send')!.after).toContain('goes by itself');
    expect(longJobs().find((j) => j.id === 'check')!.after).toContain('go on from there');
  });

  it("isn't the app's own background work", () => {
    for (const id of ['thumbs', 'previews', 'faces', 'analyse', 'fingerprints', 'sharpen']) start(id);
    expect(longJobs()).toEqual([]);
    expect(told).toEqual([false]);
  });

  it("isn't 3D preparing that went on by itself, until you ask for more", () => {
    startOnItsOwn(() => {
      askedVideo(1, {} as never);
      start('video3d');
    });
    start('export');
    expect(longJobs().map((j) => j.id)).toEqual(['export']);
    askedVideo(2, {} as never);
    expect(longJobs().map((j) => j.id)).toEqual(['video3d', 'export']);
  });

  it('is told to the backend at the start and at every change, once', () => {
    start('import-1');
    updateJob('import-1', { done: 5 });
    start('export');
    endJob('export');
    expect(told).toEqual([false, true]);
    endJob('import-1');
    expect(told).toEqual([false, true, false]);
    start('copy');
    clearJobs(); // the vault locked
    expect(told).toEqual([false, true, false, true, false]);
  });
});

describe('the computer stays awake', () => {
  it('while something you started gets on, and only then', () => {
    start('thumbs');
    expect(awake).toEqual([false]);
    start('prepare-3d');
    expect(awake).toEqual([false, true]);
    // Paused for the night: nothing happens, so it may sleep. An export goes on whatever is paused.
    setBackgroundPaused(true);
    expect(awake).toEqual([false, true, false]);
    start('export');
    expect(awake).toEqual([false, true, false, true]);
    endJob('export');
    setBackgroundPaused(false);
    endJob('prepare-3d');
    expect(awake).toEqual([false, true, false, true, false, true, false]);
  });

  it('3D that went on by itself: only once you say it is to be finished', () => {
    startOnItsOwn(() => {
      askedVideo(1, {} as never);
      start('video3d');
    });
    updateJob('video3d', { done: 1 });
    expect(awake).toEqual([false]);
    untilDone();
    updateJob('video3d', { done: 2 });
    expect(awake).toEqual([false, true]);
    expect(longJobs().map((j) => j.id)).toEqual(['video3d']);
  });
});

describe('the Lock button', () => {
  it('asks only while something runs', () => {
    const ask = vi.fn();
    setLockAsker(ask);
    requestLock();
    expect(ask).not.toHaveBeenCalled();
    start('video3d');
    requestLock();
    expect(ask).toHaveBeenCalledTimes(1);
    setLockAsker(null);
  });
});
