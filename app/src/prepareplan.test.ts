import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { IDLE_BLOCK, IDLE_LAYERS, idlePlan, layersInUse } from './prepare';
import { knownMs, noteMs, resetSpeeds } from './speeds3d';
import { betterTrack } from './track3d';
import { cleanChoices, type TrackIndex } from './trackformat';
import { aboutTime, estimate3d, frameMs, type Setup } from './video3d';

describe('preparing while idle', () => {
  const srcs = Array.from({ length: 45 }, (_, i) => `p${i}`);
  it('goes block by block, one model after another, the slow part for the next pictures before the far ones', () => {
    const plan = idlePlan(srcs, ['depth', 'outline', 'layers', 'border'], () => true);
    const kinds = plan.map((x) => x.kind).filter((k, i, all) => k !== all[i - 1]);
    // Four model changes for the first block, two for each after it (not two per picture).
    expect(kinds).toEqual(['depth', 'outline', 'layers', 'border', 'depth', 'outline', 'depth', 'outline']);
    expect(plan.slice(0, IDLE_BLOCK).map((x) => x.src)).toEqual(srcs.slice(0, IDLE_BLOCK));
    expect(plan.filter((x) => x.kind === 'layers').map((x) => x.src)).toEqual(srcs.slice(0, IDLE_LAYERS));
    expect(plan.filter((x) => x.kind === 'depth')).toHaveLength(45);
  });
  it('leaves out what is there already and what is not in use', () => {
    const plan = idlePlan(srcs, ['depth', 'border'], (kind, src) => kind === 'border' || src !== 'p3');
    expect(plan.some((x) => x.kind === 'outline' || x.kind === 'layers')).toBe(false);
    expect(plan.some((x) => x.kind === 'depth' && x.src === 'p3')).toBe(false);
    expect(plan.filter((x) => x.kind === 'depth')).toHaveLength(44);
    expect(idlePlan(srcs, ['depth', 'outline'], () => false)).toEqual([]);
  });
  it('makes only the layers the viewer draws with the settings in use', () => {
    expect(layersInUse({})).toBeNull();
    expect(layersInUse({ depthEdges3d: true, depthAuto: true })).toBeNull();
    // Lift-off on a still picture: no depth, Simple behind it, whatever fill is chosen for Layered 3D.
    expect(layersInUse({ depthLift: true, inpaintModel: 'lama' })).toEqual({ flat: true, edges: 0, fill: '' });
    expect(layersInUse({ depthLift: true, depthAuto: true, inpaintModel: 'lama' })).toEqual({ flat: false, edges: 0, fill: '' });
    expect(layersInUse({ depthLayered: true, depthMouse: true, inpaintModel: 'lama' })).toEqual({ flat: false, edges: 0, fill: 'lama' });
    expect(layersInUse({ depthLift: true, depthLayered: true, inpaintModel: 'lama', depthEdges3d: true, depthEdgesStrength: 0.7 })).toMatchObject({ flat: true, fill: 'lama', edges: 0.7 });
  });
});

describe('how long 3D takes', () => {
  beforeEach(resetSpeeds);
  afterEach(resetSpeeds);
  const setup: Setup = {
    depth: { model: 'v2-small', side: 518, detail: 'standard' }, clip: null, subject: { model: 'birefnet', side: 1024 }, plate: true,
    fill: 'lama', fillSide: 512, fillEvery: 1, edges: 0, size: 1024, every: 1, tag: 't', missing: [],
  } as Setup;
  it('learns the middle of the last runs, and one odd run does not count', () => {
    noteMs('a', 9000); // loading the model
    noteMs('a', 100);
    expect(knownMs('a')).toBeNull();
    noteMs('a', 110);
    noteMs('a', 105);
    expect(knownMs('a')).toBeGreaterThanOrEqual(105);
    expect(knownMs('a')).toBeLessThanOrEqual(110);
    noteMs('a', 4000);
    expect(knownMs('a')!).toBeLessThan(200);
    noteMs('b', NaN);
    noteMs('b', -1);
    expect(knownMs('b')).toBeNull();
  });
  it('says guess until it was measured, then uses the measured time', () => {
    const clip = [{ id: 1, kind: 'video' as const, name: 'a', durationMs: 60_000, width: 1920, height: 1080 }];
    const guess = estimate3d(clip, setup);
    expect(guess.measured).toBe(false);
    expect(guess.frames).toBe(1800);
    for (let i = 0; i < 4; i++) noteMs('frame:t', 2500);
    const real = estimate3d(clip, setup);
    expect(real.measured).toBe(true);
    expect(real.seconds).toBeCloseTo(1800 * 2.5, 5);
    expect(aboutTime(real.seconds)).toBe('about 75 minutes');
    // Another setup: made up of its models' own times; the card and the processor work side by side.
    for (let i = 0; i < 4; i++) {
      noteMs('depth:v2-small@518', 100);
      noteMs('outline:birefnet@1024', 800);
      noteMs('fill:lama@512', 300);
      noteMs('work:plate@1024', 500);
    }
    expect(frameMs({ ...setup, tag: 'other' })).toEqual({ ms: 1230, measured: true });
    expect(frameMs({ ...setup, tag: 'other', fillEvery: 3 }).ms).toBe(1030);
    for (let i = 0; i < 9; i++) noteMs('work:plate@1024', 3000);
    expect(frameMs({ ...setup, tag: 'other' }).ms).toBe(3030);
  });
  it('reads well', () => {
    expect(aboutTime(0)).toBe('about 10 seconds');
    expect(aboutTime(62)).toBe('about 60 seconds');
    expect(aboutTime(3 * 3600)).toBe('about 3.0 hours');
  });
});

describe('which prepared 3D plays', () => {
  const track = (made: number, complete: boolean, until = 1): TrackIndex => ({
    v: 2, tag: `t${made}`, kind: 'video', w: 16, h: 9, codec: 'vp09', segs: [{ n: 1, t0: 0, t1: until, frames: 24, bytes: 10 }], every: 1, complete, has: { subject: false, plate: false },
    models: { depth: 'd', subject: '', fill: '', edges: 0 }, duration: 1, made, choices: cleanChoices({}),
  });
  it('a whole one before one still being made, else the newest', () => {
    const old = track(1, true);
    const half = track(5, false);
    expect(betterTrack(old, half)).toBe(old);
    expect(betterTrack(half, old)).toBe(old);
    expect(betterTrack(old, track(9, true)).made).toBe(9);
    expect(betterTrack(null, half)).toBe(half);
    // Saved as complete by an older build, but it ends long before the video does.
    const cut = { ...track(8, true, 1), duration: 60 };
    expect(betterTrack(old, cut)).toBe(old);
  });
});
