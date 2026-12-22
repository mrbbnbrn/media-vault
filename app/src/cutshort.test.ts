import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const { api, goOn } = vi.hoisted(() => ({ api: { importsUnfinished: vi.fn(async () => [] as unknown[]), importsForget: vi.fn(async () => {}) }, goOn: vi.fn() }));
vi.mock('./api', () => ({ api, inTauri: false, onEvent: async () => () => {}, onLocked: async () => () => {} }));
vi.mock('./arrived', () => ({ goOnImport: goOn }));

import { noteCutShort, offerText, tellCutShort } from './cutshort';
import { beginJob, clearJobs, endJob } from './jobs';
import { act, dropVaultMessages, messagesNow } from './messages';

const left = { id: 5, paths: ['a'], target: null, archiveFolder: true, keepArchives: false, password: false, since: 1, done: 1240, total: 5000 };
beforeEach(() => {
  vi.useFakeTimers();
  clearJobs();
  dropVaultMessages();
  goOn.mockClear();
  api.importsForget.mockClear();
  api.importsUnfinished.mockResolvedValue([left]);
});
afterEach(() => vi.useRealTimers());

describe('after a lock', () => {
  it('offers once to go on with an import', async () => {
    await tellCutShort('v');
    const [m] = messagesNow();
    expect(m.text).toMatch(/^An import was cut short: 1.240 of 5.000 files were done\.$/);
    expect(api.importsForget).not.toHaveBeenCalled();
    vi.advanceTimersByTime(20_000);
    expect(api.importsForget).toHaveBeenCalledWith([5]);
  });

  it('“Go on” does, and the note stays until that import has its own', async () => {
    await tellCutShort('v');
    act(messagesNow()[0]);
    expect(goOn).toHaveBeenCalledWith([left]);
    vi.advanceTimersByTime(60_000);
    expect(api.importsForget).not.toHaveBeenCalled();
  });

  it('locked again before it was seen: it is offered again', async () => {
    let gone = false;
    await tellCutShort('v', () => gone);
    gone = true;
    vi.advanceTimersByTime(60_000);
    expect(api.importsForget).not.toHaveBeenCalled();
  });

  it('says how far converting and copying came, in the same vault only', async () => {
    api.importsUnfinished.mockResolvedValue([]);
    const run = () => {
      beginJob({ id: 'convert', label: 'Converting', long: true, done: 3, total: 10 });
      beginJob({ id: 'faces', label: 'Scanning faces', long: true, done: 1, total: 2 });
      beginJob({ id: 'copy', label: 'Copying', long: true, done: 1, total: 2 });
      endJob('copy');
    };
    run();
    noteCutShort('v');
    clearJobs();
    await tellCutShort('v');
    expect(messagesNow().map((m) => m.text)).toEqual(['Converting stopped when the vault was locked: 3 of 10 items done.']);
    dropVaultMessages();
    await tellCutShort('v');
    run();
    noteCutShort('v');
    await tellCutShort('another');
    expect(messagesNow()).toEqual([]);
  });

  it('names several together', () => {
    expect(offerText([left, left])).toBe('2 imports were cut short.');
    expect(offerText([{ ...left, done: 0, total: 0 }])).toContain('before it got going');
  });
});
