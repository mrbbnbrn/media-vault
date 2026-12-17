// Preparing 3D for videos, with the models, the worker and the vault stood in
// for: what is saved, in which order, and what Stop, a lock or a failure leave.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { api } from './api';
import { lockListeners } from './mockbus';
import { resetSpeeds } from './speeds3d';
import { cleanChoices, packIndex, parseIndex, type TrackIndex } from './trackformat';
import { prep3dState, prepare3d, setPrepSource, stopPrepare3d, type Want3d } from './video3d';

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

  it('keeps the old 3D until the new one is whole', async () => {
    oldTrack(1);
    source(40);
    prepare3d([video(1)], choices);
    await until(() => !prep3dState().running && !!indexOf(1));
    expect(indexOf(1)!.complete).toBe(true);
    expect(vault.has('1|old.i')).toBe(false);
    expect(events.indexOf('delete old.i')).toBeGreaterThan(events.lastIndexOf('save i'));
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
