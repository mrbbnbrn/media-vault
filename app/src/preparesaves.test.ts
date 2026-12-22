// Preparing pictures: what counts as done is what is in the vault, not what was worked out.

import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { api, DEFAULT_VIEWER, type AppConfig, type Item } from './api';
import { forgetDepth, setDepthCompute } from './depth';
import { setPrefsConfig } from './prefs';
import { resetSpeeds, noteMs } from './speeds3d';
import { applySubjectSetup, forgetSubjects, setSubjectCompute } from './subject';
import { dismiss, messagesNow } from './messages';
import { forgetMade, prepareInBackground, rebuildState, setOutlinesToo, stopRebuild, whenPlanned } from './prepare';

const FULL = 'There is not enough space on the disk. (os error 112)';
let saved: Map<number, Uint8Array>;
let trouble: (id: number) => string;
let made: number;

const until = async (ok: () => boolean) => {
  const t = Date.now();
  while (!ok()) {
    if (Date.now() - t > 15_000) throw new Error('waited too long');
    await new Promise((r) => setTimeout(r, 2));
  }
};
const go = async () => {
  prepareInBackground({ what: 'the whole vault', filters: [{ kinds: ['image'] }], inUse: true });
  await until(() => !rebuildState().running);
  return rebuildState().note ?? '';
};

beforeEach(() => {
  saved = new Map();
  trouble = () => '';
  made = 0;
  vi.spyOn(console, 'warn').mockImplementation(() => {});
  const pics = Array.from({ length: 5 }, (_, i) => ({ id: i + 1, kind: 'image', deletedAt: null }) as unknown as Item);
  vi.spyOn(api, 'queryItems').mockResolvedValue(pics);
  vi.spyOn(api, 'depthInfo').mockResolvedValue({ available: true, model: 'v2-small', inputSide: 518 } as never);
  vi.spyOn(api, 'subjectInfo').mockResolvedValue({ available: false } as never);
  vi.spyOn(api, 'uiGet').mockResolvedValue(null);
  vi.spyOn(api, 'uiSet').mockResolvedValue(undefined as never);
  vi.spyOn(api, 'derivedHave').mockImplementation(async () => [...saved.keys()]);
  vi.spyOn(api, 'derivedGet').mockImplementation(async (id) => saved.get(id) ?? null);
  vi.spyOn(api, 'derivedPut').mockImplementation(async (id, _k, _m, b) => {
    const why = trouble(id);
    if (why) throw new Error(why);
    saved.set(id, b);
  });
  setDepthCompute(async () => {
    made++;
    return { w: 1, h: 1, data: new Uint8Array([9]) };
  });
});
afterEach(() => {
  stopRebuild();
  for (const m of [...messagesNow()]) dismiss(m.id);
  setDepthCompute(null);
  forgetDepth();
  vi.restoreAllMocks();
});

it('a full drive ends it at the first map, says so, and the request stays in the vault', async () => {
  trouble = () => FULL;
  const note = await go();
  expect(made).toBe(1);
  expect(note).toContain("the vault's drive is full");
  expect(note).toContain('0 of 5 maps are saved');
  expect(messagesNow().map((m) => m.kind)).toEqual(['problem']);
  await new Promise((r) => setTimeout(r, 700));
  expect(JSON.parse(vi.mocked(api.uiSet).mock.calls.at(-1)![1] as string)).toMatchObject({ pictures: [{ what: 'the whole vault' }] });
  // Room again: the one still in memory is saved too.
  trouble = () => '';
  expect(await go()).toContain('Done');
  expect([...saved.keys()].sort()).toEqual([1, 2, 3, 4, 5]);
  expect(made).toBe(5);
  await new Promise((r) => setTimeout(r, 700));
  expect(vi.mocked(api.uiSet).mock.calls.at(-1)![1]).toBe('');
});

it('one that could not be saved is not counted as done', async () => {
  trouble = (id) => (id === 3 ? 'That item is odd.' : '');
  expect(await go()).toMatch(/4 maps worked out.*1 didn't work out/s);
  expect([...saved.keys()].sort()).toEqual([1, 2, 4, 5]);
  trouble = () => '';
  await go();
  expect(saved.has(3)).toBe(true);
  // Whatever the reason: not a whole night for nothing.
  saved.clear();
  forgetMade();
  made = 0;
  trouble = () => 'The drive does not answer.';
  expect(await go()).toContain('nothing could be saved (The drive does not answer)');
  expect(made).toBe(3);
});

it('after the saved ones were cleared they are saved again', async () => {
  await go();
  expect(saved.size).toBe(5);
  saved.clear();
  forgetMade();
  expect(await go()).toContain('5 maps');
  expect(saved.size).toBe(5);
});

it('in a window nobody sees it goes on without waiting on timers', async () => {
  vi.stubGlobal('document', { hidden: true });
  const wait = vi.fn();
  vi.stubGlobal('requestIdleCallback', wait);
  try {
    expect(await go()).toContain('5 maps');
    expect(wait).not.toHaveBeenCalled();
  } finally {
    vi.unstubAllGlobals();
  }
});

it('says how much there is and how long it takes, and leaves out outlines nothing uses', async () => {
  const store = new Map<string, string>();
  vi.stubGlobal('localStorage', { getItem: (k: string) => store.get(k) ?? null, setItem: (k: string, v: string) => void store.set(k, v) });
  const kinds = new Map<string, Uint8Array>();
  vi.mocked(api.derivedHave).mockImplementation(async (k) => [...kinds.keys()].filter((x) => x.startsWith(`${k}|`)).map((x) => Number(x.split('|')[1])));
  vi.mocked(api.derivedGet).mockImplementation(async (id, k) => kinds.get(`${k}|${id}`) ?? null);
  vi.mocked(api.derivedPut).mockImplementation(async (id, k, _m, b) => void kinds.set(`${k}|${id}`, b));
  const prefs = (depthEdges3d: boolean) => setPrefsConfig({ viewer: { ...DEFAULT_VIEWER, depthEdges3d } } as unknown as AppConfig);
  let outlined = 0;
  setSubjectCompute(async () => {
    outlined++;
    return { w: 1, h: 1, data: new Uint8Array([0]) };
  });
  applySubjectSetup({ model: 'birefnet', side: 1024 });
  resetSpeeds();
  for (let i = 0; i < 3; i++) {
    noteMs('still:depth:v2-small@518', 60_000);
    noteMs('still:outline:birefnet@1024', 600_000);
  }
  try {
    const done = go();
    expect(await whenPlanned()).toBe('5 maps, about 5 minutes');
    expect(rebuildState().note).toContain('Outlines are left out');
    await done;
    expect([made, outlined]).toEqual([5, 0]);
    expect(rebuildState().plan).toBeNull();
    // Nothing left: said instead of a time.
    void go();
    expect(await whenPlanned()).toContain('Nothing to do');
    // Ticked: outlines too.
    kinds.clear();
    forgetMade();
    setOutlinesToo(true);
    const more = go();
    expect(await whenPlanned()).toBe('10 maps, about 55 minutes');
    await more;
    expect(outlined).toBe(5);
    // An effect that needs them is on: without the tick as well.
    setOutlinesToo(false);
    prefs(true);
    kinds.clear();
    forgetMade();
    await go();
    expect(outlined).toBe(10);
  } finally {
    prefs(false);
    setSubjectCompute(null);
    forgetSubjects();
    applySubjectSetup(null);
    resetSpeeds();
    vi.unstubAllGlobals();
  }
});
