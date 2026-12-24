// Preparing 3D for videos, with the models, the worker and the vault stood in
// for: what is saved, in which order, and what Stop, a lock or a failure leave.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { api, vaultSession } from './api';
import { lockListeners } from './mockbus';
import { setShowing } from './bgpace';
import { jobList } from './jobs';
import { resetSpeeds } from './speeds3d';
import { cleanChoices, packIndex, parseIndex, type TrackIndex } from './trackformat';
import { endPrepare3d, endPrepare3dOf, prep3dState, prepare3d, setPrepSource, stopPrepare3d, stopPrepare3dOf, type Want3d } from './video3d';
import { prepareInBackground, rebuildState, stopRebuild } from './prepare';
import { leftFromBefore } from './asked3d';
import { resumeLeft } from './resume3d';
import { act, dismiss, messagesNow } from './messages';

const W = 4;
const H = 2;
/** Frames per saved piece in the pretend worker. */
const PIECE = 10;

/** What the pretend vault holds: `<item>|<name>` → bytes. */
let vault: Map<string, Uint8Array>;
let events: string[];
/** How many frames were handed on and not finished yet, at most. */
let mostWaiting: number;
let finishMs: number;
let failFinishAt: number;

class FakeWorker {
  onmessage: ((e: { data: unknown }) => void) | null = null;
  onerror: unknown = null;
  private square: boolean;
  private finished = 0;
  private waiting: { id: number; n: number }[] = [];
  private seg = 0;
  private dead = false;
  private pumping = false;
  constructor(url: URL | string) {
    this.square = String(url).includes('squareworker');
  }
  terminate() {
    this.dead = true;
  }
  addEventListener() {}
  postMessage(m: { id: number; op?: string; n?: number; drop?: boolean; frames?: ArrayBuffer[]; side?: number }) {
    const say = (data: Record<string, unknown>) => setImmediate(() => !this.dead && this.onmessage?.({ data: { id: m.id, ...data } }));
    if (this.square) return void say({ frames: m.frames, squares: m.frames!.map(() => new ArrayBuffer(4)) });
    if (m.op === 'init') return void say({ codec: 'vp09' });
    if (m.op === 'calm') {
      events.push(`calm ${m.n}`);
      return void say({ depth: { w: 1, h: 1, data: new Uint8Array([100]) }, mask: null, hole: null, square: null, luma: new Float32Array(64 * 36), cut: false, moving: 0 });
    }
    if (m.op === 'finish') {
      this.waiting.push({ id: m.id, n: m.n! });
      mostWaiting = Math.max(mostWaiting, this.waiting.length);
      void this.pump();
      return;
    }
    // end
    if (m.drop) for (const q of this.waiting.splice(0)) setImmediate(() => !this.dead && this.onmessage?.({ data: { id: q.id, segments: [] } }));
    const end = () => (this.waiting.length || this.pumping ? void setImmediate(end) : say({ segments: this.finished > this.seg * PIECE ? [this.piece(this.seg * PIECE, this.finished - 1)] : [] }));
    end();
  }
  private piece(a: number, b: number) {
    this.seg++;
    return { bytes: new Uint8Array([a, b]), t0: a / 10, t1: b / 10, frames: b - a + 1 };
  }
  private async pump() {
    if (this.pumping) return;
    this.pumping = true;
    while (this.waiting.length) {
      await new Promise((r) => (finishMs ? setTimeout(r, finishMs) : setImmediate(r)));
      const q = this.waiting.shift();
      if (!q || this.dead) break;
      if (q.n === failFinishAt) {
        this.onmessage?.({ data: { id: q.id, error: 'the encoder stopped' } });
        continue;
      }
      this.finished++;
      const segs = this.finished % PIECE === 0 ? [this.piece(this.seg * PIECE, this.finished - 1)] : [];
      this.onmessage?.({ data: { id: q.id, segments: segs, ms: 1 } });
    }
    this.pumping = false;
  }
}

/** A pretend video of `frames` frames at 10 fps. `onRead`: called with each frame's number. */
function source(frames: number, onRead: (n: number) => void = () => {}) {
  setPrepSource(async (_it, _size, from) => {
    let n = Math.ceil(from * 10 - 1e-6);
    return {
      w: W, h: H, fps: 10, duration: frames / 10,
      next: async () => {
        if (n >= frames) return null;
        onRead(n);
        return { t: n++ / 10, rgba: new Uint8ClampedArray(W * H * 4) };
      },
      close: () => {},
    };
  });
}

const video = (id: number): Want3d => ({ id, kind: 'video', name: `clip ${id}`, durationMs: 5000 });
const choices = cleanChoices({ depthModel: 'v2-small' });
const until = async (ok: () => boolean) => {
  const t0 = Date.now();
  while (!ok()) {
    if (Date.now() - t0 > 20_000) throw new Error('waited too long');
    await new Promise((r) => setTimeout(r, 2));
  }
};
const indexOf = (id: number) => {
  const k = [...vault.keys()].find((x) => x.startsWith(`${id}|`) && x.endsWith('.i') && !x.includes('old'));
  return k ? parseIndex(vault.get(k)) : null;
};

beforeEach(() => {
  vault = new Map();
  events = [];
  mostWaiting = 0;
  finishMs = 0;
  failFinishAt = -1;
  resetSpeeds();
  vi.stubGlobal('Worker', FakeWorker);
  vi.spyOn(console, 'warn').mockImplementation(() => {});
  vi.spyOn(api, 'depthInfo').mockResolvedValue({ available: true, problem: null, folder: null, device: 'gpu', deviceKnown: true, sharedRuntime: false, model: 'v2-small', inputSide: 518 });
  vi.spyOn(api, 'depthEstimateMany').mockImplementation(async (_r, sq) => {
    events.push(`depth ${sq.length}`);
    return sq.map(() => ({ w: 1, h: 1, data: new Uint8Array([100]) }));
  });
  vi.spyOn(api, 'derivedGet').mockImplementation(async (id, _k, name) => vault.get(`${id}|${name}`) ?? null);
  vi.spyOn(api, 'derivedPut').mockImplementation(async (id, _k, name, b) => {
    events.push(`save ${name.split('.').pop()}`);
    vault.set(`${id}|${name}`, b instanceof Uint8Array ? b : new Uint8Array(b));
  });
  vi.spyOn(api, 'derivedPieces').mockImplementation(async (id, tag) => [...vault.keys()].filter((k) => k.startsWith(`${id}|${tag}.s`)).map((k) => Number(k.split('.s').pop())));
  vi.spyOn(api, 'derivedDropPieces').mockImplementation(async (id, tag, ns) => ns.filter((n) => vault.delete(`${id}|${tag}.s${n}`)).length);
  vi.spyOn(api, 'derivedSummary').mockImplementation(async (ids) => [...new Set([...vault.keys()].filter((k) => ids?.includes(Number(k.split('|')[0]))).map((k) => k.split('|')[1].replace(/\.(i|s\d+)$/, '')))]
    .map((model) => ({ kind: 'track', model, count: 1, bytes: 1 }) as never));
  vi.spyOn(api, 'derivedRemove').mockImplementation(async (ids, tags) => {
    let n = 0;
    for (const k of [...vault.keys()]) if (ids?.includes(Number(k.split('|')[0])) && (tags as [string, string][]).some(([, t]) => k.split('|')[1].startsWith(`${t}.`))) {
      events.push(`delete ${k.split('|')[1]}`);
      vault.delete(k);
      n++;
    }
    return n as never;
  });
});

afterEach(async () => {
  stopPrepare3d();
  await until(() => !prep3dState().running);
  setPrepSource(null);
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

/** A video that has prepared 3D made with other choices. */
function oldTrack(id: number) {
  const i: TrackIndex = {
    v: 1, tag: 'old', kind: 'video', w: W, h: H, codec: 'x', segs: [{ n: 0, t0: 0, t1: 5, frames: 50, bytes: 1 }], every: 1, complete: true,
    has: { subject: false, plate: false }, models: { depth: 'd', subject: '', fill: '', edges: 0 }, duration: 5, made: 1,
  };
  vault.set(`${id}|old.i`, packIndex(i));
  vault.set(`${id}|old.s0`, new Uint8Array([1]));
}

describe('preparing 3D for a video', { timeout: 60_000 }, () => {
  it('saves every piece in order and goes on with the models while the worker finishes', async () => {
    source(95);
    finishMs = 2;
    prepare3d([video(1)], choices);
    await until(() => !prep3dState().running && !!indexOf(1));
    const idx = indexOf(1)!;
    expect(idx.complete).toBe(true);
    expect(idx.segs.map((s) => [s.n, s.frames, s.t0, s.t1])).toEqual(Array.from({ length: 10 }, (_, i) => [i, i === 9 ? 5 : 10, i, i === 9 ? 9.4 : i + 0.9]));
    // Not frame by frame: several frames were handed on before the first was finished, but never a whole video's worth.
    expect(mostWaiting).toBeGreaterThan(8);
    expect(mostWaiting).toBeLessThanOrEqual(24 + 8);
    // The second block's depth didn't wait until the first block was all finished and saved.
    const secondDepth = events.findIndex((e, i) => e.startsWith('depth') && events.slice(0, i).includes('calm 23'));
    expect(events.indexOf('save s1')).toBeGreaterThan(secondDepth);
    // Frames are calmed in order.
    expect(events.filter((e) => e.startsWith('calm')).map((e) => Number(e.slice(5)))).toEqual(Array.from({ length: 95 }, (_, i) => i));
  });

  it('waits while something that moves is being watched, says so, and Stop works meanwhile', async () => {
    source(60);
    setShowing(true);
    try {
      prepare3d([video(1)], choices);
      await until(() => prep3dState().waiting);
      await new Promise((r) => setTimeout(r, 700));
      expect(events).toEqual([]);
      expect(jobList().find((j) => j.id === 'video3d')!.detail).toBe('clip 1 · waiting while something plays');
      setShowing(false);
      await until(() => events.includes('calm 30'));
      setShowing(true); // in the middle of it: the next piece of work waits
      await until(() => prep3dState().waiting);
      const n = events.filter((e) => e.startsWith('depth')).length;
      await new Promise((r) => setTimeout(r, 700));
      expect(events.filter((e) => e.startsWith('depth'))).toHaveLength(n);
      stopPrepare3d();
      await until(() => !prep3dState().running);
      expect([prep3dState().waiting, indexOf(1)?.complete]).toEqual([false, false]);
    } finally {
      setShowing(false);
    }
  });

  it('keeps the old 3D until the new one is whole', async () => {
    oldTrack(1);
    source(40);
    prepare3d([video(1)], choices);
    await until(() => !prep3dState().running && !!indexOf(1));
    expect(indexOf(1)!.complete).toBe(true);
    expect(vault.has('1|old.i')).toBe(false);
    expect(events.indexOf('delete old.i')).toBeGreaterThan(events.lastIndexOf('save i'));
  });

  it('deleting it meanwhile waits for the last piece, so nothing is left that says it is there', async () => {
    source(400);
    finishMs = 1;
    prepare3d([video(1), video(2)], choices);
    await until(() => (indexOf(1)?.segs.length ?? 0) >= 2);
    const tag = indexOf(1)!.tag;
    // Another item's, or 3D made some other way: this one goes on.
    expect(await endPrepare3dOf([2], [tag])).toBeNull();
    expect(await endPrepare3dOf([1], ['old'])).toBeNull();
    expect(prep3dState().stopping).toBe(false);
    expect(await endPrepare3dOf([1], [tag])).toBe('clip 1');
    for (const k of [...vault.keys()]) if (k.startsWith('1|')) vault.delete(k);
    await until(() => (indexOf(2)?.segs.length ?? 0) >= 1);
    expect([...vault.keys()].filter((k) => k.startsWith('1|'))).toEqual([]);
    // All of it: everything stops first.
    await endPrepare3d();
    expect(prep3dState().running).toBe(false);
    vault.clear();
    await new Promise((r) => setTimeout(r, 30));
    expect(vault.size).toBe(0);
  });

  it('pieces its list names but that are gone are made again', async () => {
    source(45);
    prepare3d([video(1)], choices);
    await until(() => !prep3dState().running && !!indexOf(1));
    const whole = indexOf(1)!;
    expect(whole.complete).toBe(true);
    vault.delete(`1|${whole.tag}.s1`);
    vault.delete(`1|${whole.tag}.s2`);
    events = [];
    prepare3d([video(1)], choices);
    await until(() => !prep3dState().running);
    const again = indexOf(1)!;
    expect(again.complete).toBe(true);
    expect(again.segs.reduce((n, g) => n + g.frames, 0)).toBe(45);
    for (const g of again.segs) expect(vault.has(`1|${again.tag}.s${g.n}`), `piece ${g.n}`).toBe(true);
    expect(events).not.toContain('save s0');
  });

  it('made again with fewer pieces, the old ones left over go', async () => {
    source(45);
    prepare3d([video(1)], choices);
    await until(() => !prep3dState().running && !!indexOf(1));
    const tag = indexOf(1)!.tag;
    // Its list is lost and there are more pieces than the new one gets; another video's stay.
    vault.delete(`1|${tag}.i`);
    for (const k of [`1|${tag}.s7`, `1|${tag}.s12`, `2|${tag}.s7`]) vault.set(k, new Uint8Array([1]));
    prepare3d([video(1)], choices);
    await until(() => !prep3dState().running);
    const now = indexOf(1)!;
    expect(now.complete).toBe(true);
    const there = (id: number) => [...vault.keys()].filter((k) => k.startsWith(`${id}|${tag}.s`)).map((k) => Number(k.split('.s').pop())).sort((a, b) => a - b);
    expect(there(1)).toEqual(now.segs.map((g) => g.n));
    expect(there(2)).toEqual([7]);
  });

  it('nothing worked out for one vault is saved in the next', async () => {
    // Vault A is open; the models are at a block when it is locked and B is opened.
    vi.spyOn(api, 'openVault').mockRestore();
    await api.openVault('D:\\Vaults\\Archive');
    const a = vaultSession();
    const inB: string[] = [];
    let open = a;
    vi.spyOn(api, 'derivedPut').mockImplementation(async (id, _k, name, b, session) => {
      // (As the backend answers: derived.rs.)
      if (session != null && session !== open) throw new Error('The vault was closed meanwhile.');
      if (open !== a) inB.push(`${id}|${name}`);
      else vault.set(`${id}|${name}`, b);
    });
    let release: () => void = () => {};
    let calls = 0;
    vi.spyOn(api, 'depthEstimateMany').mockImplementation(async (_r, sq) => {
      if (++calls === 5) await new Promise<void>((r) => (release = r));
      return sq.map(() => ({ w: 1, h: 1, data: new Uint8Array([100]) }));
    });
    source(200);
    prepare3d([video(1)], choices);
    await until(() => calls === 5);
    lockListeners.forEach((f) => f('button' as never));
    await api.openVault('D:\\Vaults\\Archive');
    open = vaultSession();
    expect(open).not.toBe(a);
    release();
    await until(() => !prep3dState().running);
    expect(inB).toEqual([]);
  });

  it('Stop keeps what is done and the old 3D, and the next time carries on', async () => {
    oldTrack(1);
    source(200, (n) => {
      if (n === 100) stopPrepare3d();
    });
    prepare3d([video(1)], choices);
    await until(() => !prep3dState().running);
    expect(vault.has('1|old.i')).toBe(true);
    const half = indexOf(1)!;
    expect(half.complete).toBe(false);
    const upTo = half.segs[half.segs.length - 1].t1;
    expect(upTo).toBeGreaterThan(2);
    expect(upTo).toBeLessThan(10.5);
    // Again: from there on, no frame twice or missing.
    const read: number[] = [];
    source(200, (n) => read.push(n));
    prepare3d([video(1)], choices);
    await until(() => !prep3dState().running);
    expect(read[0]).toBe(Math.round(upTo * 10) + 1);
    const idx = indexOf(1)!;
    expect(idx.complete).toBe(true);
    expect(idx.segs.reduce((n, s) => n + s.frames, 0)).toBe(200);
    expect(vault.has('1|old.i')).toBe(false);
  });

  it('what is asked for while it is stopping starts right after', async () => {
    let pressed = false;
    source(120, (n) => {
      if (n !== 60 || pressed) return;
      pressed = true;
      stopPrepare3d();
      prepare3d([video(1), video(2)], choices);
    });
    prepare3d([video(1)], choices);
    await until(() => !prep3dState().running && !!indexOf(2)?.complete);
    expect(indexOf(1)!.complete).toBe(true);
    expect(indexOf(2)!.complete).toBe(true);
  });

  it('a failure in the worker stops that video, keeps its old 3D, and the next one still runs', async () => {
    oldTrack(1);
    failFinishAt = 33;
    source(60, () => {});
    prepare3d([video(1)], choices);
    await until(() => !prep3dState().running);
    expect(prep3dState().lastError).toContain('the encoder stopped');
    expect(indexOf(1)!.complete).toBe(false);
    expect(vault.has('1|old.i')).toBe(true);
    failFinishAt = -1;
    prepare3d([video(2)], choices);
    await until(() => !prep3dState().running && !!indexOf(2));
    expect(indexOf(2)!.complete).toBe(true);
  });

  it('a lock ends it at once: nothing more is saved, and it is no failure', async () => {
    let saves = -1;
    const before = prep3dState().lastError;
    source(200, (n) => {
      if (n !== 80) return;
      for (const f of lockListeners) f('manual' as never);
      saves = events.filter((e) => e.startsWith('save')).length;
    });
    finishMs = 1;
    prepare3d([video(1)], choices);
    await until(() => saves >= 0 && !prep3dState().running);
    // (One being saved at that very moment may still end.)
    expect(events.filter((e) => e.startsWith('save')).length).toBeLessThanOrEqual(saves + 2);
    expect(prep3dState().lastError).toBe(before);
    expect(prep3dState().queue).toEqual([]);
  });
});

describe('3D preparing goes on after the vault was closed', { timeout: 60_000 }, () => {
  /** The vault's own setting with the list, and the items that are still in it. */
  let kept: string | null;
  let gone: Set<number>;
  let starts: Map<string, string>;
  /** Videos that are still being prepared whenever the test looks (a minute and more each). */
  const longVideos = () => {
    source(40_000);
    finishMs = 2;
  };
  const lock = () => { for (const f of lockListeners) f('manual' as never); };
  const list = () => (kept ? JSON.parse(kept) as { videos: { c: { lift: boolean }; ids: number[] }[]; pictures: { what: string; again?: boolean }[] } : null);
  const ids = () => (list()?.videos ?? []).flatMap((g) => g.ids).sort();
  const written = () => new Promise((r) => setTimeout(r, 700));
  const said = () => messagesNow().find((m) => /3D preparing/.test(m.text));

  beforeEach(() => {
    lock(); // (a new vault: nothing left from the test before)
    kept = null;
    gone = new Set();
    starts = new Map();
    for (const m of messagesNow()) dismiss(m.id);
    vi.stubGlobal('localStorage', { getItem: (k: string) => starts.get(k) ?? null, setItem: (k: string, v: string) => void starts.set(k, v), removeItem: (k: string) => void starts.delete(k) });
    vi.spyOn(api, 'uiGet').mockImplementation(async () => kept);
    vi.spyOn(api, 'uiSet').mockImplementation(async (k, v) => void (k === 'prepare3d' && (kept = v || null)));
    vi.spyOn(api, 'getItem').mockImplementation(async (id) => {
      if (gone.has(id)) throw new Error('not there');
      return { id, kind: 'video', name: `clip ${id}`, width: 100, height: 50, durationMs: 5000, deletedAt: null } as never;
    });
  });
  afterEach(async () => {
    stopRebuild();
    await until(() => !rebuildState().running);
  });

  it('what was asked for is kept, item by item, until it is done', async () => {
    source(30);
    prepare3d([video(1), video(2)], choices);
    expect(prep3dState().running).toBe(true);
    await until(() => !prep3dState().running && !!indexOf(2)?.complete);
    await written();
    expect(list()).toBeNull();
    // Locked part way: the one done is out, the one begun and the one waiting stay.
    source(100);
    prepare3d([video(3), video(4), video(5)], choices);
    await until(() => prep3dState().current?.id === 4);
    finishMs = 100; // (it stays with this one)
    await written();
    lock();
    await until(() => !prep3dState().running);
    expect(indexOf(3)!.complete).toBe(true);
    expect(ids()).toEqual([4, 5]);
  });

  it('goes on after the unlock with the choices of each, and says so', async () => {
    const lifted = { ...choices, every: 2 as const };
    kept = JSON.stringify({ videos: [{ c: choices, ids: [1, 2] }, { c: lifted, ids: [3] }], pictures: [] });
    gone.add(2);
    source(30);
    await resumeLeft();
    expect(said()!.text).toContain('2 videos and GIFs');
    await until(() => !prep3dState().running);
    expect(indexOf(1)!.complete).toBe(true);
    expect(indexOf(3)!.every).toBe(2);
    expect(indexOf(2)).toBeNull();
    await written();
    expect(list()).toBeNull();
    expect(starts.size).toBe(0);
  });

  it("Stop and “Don't” forget it, a lock doesn't", async () => {
    longVideos();
    prepare3d([video(1), video(2), video(3)], choices);
    await written();
    expect(ids()).toEqual([1, 2, 3]);
    stopPrepare3dOf(2);
    await written();
    expect(ids()).toEqual([1, 3]);
    lock();
    await until(() => !prep3dState().running);
    expect(ids()).toEqual([1, 3]);
    await resumeLeft();
    expect(prep3dState().running).toBe(true);
    expect(said()!.actions!.map((a) => a.label)).toEqual(["Keep going until it's done", "Don't"]);
    act(said()!, said()!.actions![1]);
    await until(() => !prep3dState().running);
    await written();
    expect(list()).toBeNull();
  });

  it("asked for something new before it goes on: what was left isn't lost", async () => {
    kept = JSON.stringify({ videos: [{ c: choices, ids: [7, 8] }], pictures: [] });
    longVideos();
    prepare3d([video(1)], choices);
    await written();
    expect(ids()).toEqual([1, 7, 8]);
    await resumeLeft();
    expect(prep3dState().queue.map((q) => q.id)).toEqual([7, 8]);
  });

  it('asked for again with other choices, or stopped, before it goes on: that counts', async () => {
    kept = JSON.stringify({ videos: [{ c: choices, ids: [1, 2] }], pictures: [] });
    source(30);
    await leftFromBefore();
    prepare3d([video(1)], { ...choices, every: 2 });
    await resumeLeft();
    await until(() => !prep3dState().running);
    expect([indexOf(1)!.every, indexOf(2)!.every]).toEqual([2, 1]);
    dismiss(said()!.id);
    lock();
    kept = JSON.stringify({ videos: [{ c: choices, ids: [3] }], pictures: [] });
    await leftFromBefore();
    stopPrepare3d();
    await resumeLeft();
    expect(prep3dState().running).toBe(false);
    expect(said()).toBeUndefined();
    await written();
    expect(list()).toBeNull();
  });

  it('nothing of one vault gets into the next', async () => {
    longVideos();
    prepare3d([video(1)], choices);
    lock();
    kept = null; // another vault
    await until(() => !prep3dState().running);
    await written();
    expect(kept).toBeNull();
  });

  it('a full drive ends it at once, and it goes on after the next unlock', async () => {
    source(60);
    vi.mocked(api.derivedPut).mockRejectedValue(new Error('There is not enough space on the disk. (os error 112)'));
    vi.mocked(api.derivedPut).mockClear();
    prepare3d([video(1), video(2), video(3)], choices);
    await until(() => !prep3dState().running);
    expect(prep3dState().lastError).toBe("the vault's drive is full");
    expect(api.derivedPut).toHaveBeenCalledTimes(1);
    const m = messagesNow().find((x) => x.text.includes('drive is full'))!;
    expect(m.kind).toBe('problem');
    dismiss(m.id);
    await written();
    expect(ids()).toEqual([1, 2, 3]);
  });

  it('after three starts that got nowhere it only offers to go on', async () => {
    kept = JSON.stringify({ videos: [{ c: choices, ids: [1] }], pictures: [] });
    longVideos();
    await resumeLeft();
    // (Counted at once: the app may go down before anything is saved.)
    expect([...starts.values()]).toEqual([expect.stringMatching(/^\w+ 1$/)]);
    const run = [...starts.values()][0].split(' ')[0];
    // (The name is kept with the list.)
    await written();
    expect((JSON.parse(kept!) as { run: string }).run).toBe(run);
    // An ordinary lock isn't the app going down: taken back, however often that happens with nothing finished.
    lock();
    await until(() => !prep3dState().running);
    dismiss(said()!.id);
    expect(starts.size).toBe(0);
    kept = JSON.stringify({ run, videos: [{ c: choices, ids: [1] }], pictures: [] });
    await resumeLeft();
    expect([...starts.values()]).toEqual([`${run} 1`]);
    lock();
    await until(() => !prep3dState().running);
    dismiss(said()!.id);
    expect(starts.size).toBe(0);
    starts.set('mv-3d-starts', `${run} 3`);
    // Another vault's list has nothing to do with it.
    const mine = kept;
    kept = JSON.stringify({ run: 'other', videos: [{ c: choices, ids: [2] }], pictures: [] });
    await resumeLeft();
    expect(prep3dState().running).toBe(true);
    lock();
    await until(() => !prep3dState().running);
    dismiss(said()!.id);
    kept = mine;
    starts.set('mv-3d-starts', `${run} 3`);
    await resumeLeft();
    expect(said()!.actions!.map((a) => a.label)).toEqual(['Try again', 'Forget it']);
    expect(prep3dState().running).toBe(false);
    expect(ids()).toEqual([1]);
    act(said()!, said()!.actions![1]);
    await written();
    expect(list()).toBeNull();
  });

  it('pictures: the request goes on, and never clears again what was made since', async () => {
    vi.spyOn(api, 'depthInfo').mockResolvedValue({ available: true, model: 'v2-small', inputSide: 518 } as never);
    vi.spyOn(api, 'subjectInfo').mockResolvedValue({ available: false } as never);
    vi.spyOn(api, 'queryItems').mockResolvedValue([{ id: 1, kind: 'image', deletedAt: null }] as never);
    const clear = vi.spyOn(api, 'derivedRemove').mockResolvedValue(1);
    let have: (i: number[]) => void = () => {};
    vi.spyOn(api, 'derivedHave').mockImplementation(() => new Promise((ok) => (have = ok)));
    prepareInBackground({ what: 'the whole vault', filters: [{ kinds: ['image'] }], again: true, inUse: true });
    await until(() => clear.mock.calls.length > 0);
    await written();
    expect(list()!.pictures).toEqual([{ what: 'the whole vault', filters: [{ kinds: ['image'] }], again: false, inUse: true }]);
    lock();
    have([]);
    await until(() => !rebuildState().running);
    clear.mockClear();
    vi.spyOn(api, 'derivedHave').mockResolvedValue([1]);
    await resumeLeft();
    expect(said()!.text).toContain('the pictures of the whole vault');
    await until(() => !rebuildState().running);
    await written();
    expect(clear).not.toHaveBeenCalled();
    expect(list()).toBeNull();
  });
});
