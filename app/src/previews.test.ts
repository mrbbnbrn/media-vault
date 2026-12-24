import { describe, expect, it } from 'vitest';
import { FRAMES, framePosition, frameTimes, previewPlan, restAfter, tinyPieces } from './previews';
import { gifFrames } from './tinyclip';

describe('preview clips', () => {
  it('takes 48 frames from four moments of a long video', () => {
    const t = frameTimes(600);
    expect(t).toHaveLength(FRAMES);
    expect(t[0]).toBeCloseTo(60);
    expect(t[1] - t[0]).toBeCloseTo(0.125);
    expect(t[12]).toBeCloseTo(198);
    expect(Math.max(...t)).toBeLessThan(600);
  });
  it('spreads frames over a short video', () => {
    const t = frameTimes(3);
    expect(t).toHaveLength(FRAMES);
    expect(t[0]).toBe(0);
    expect(Math.max(...t)).toBeLessThan(3);
    expect(t[47]).toBeGreaterThan(t[46]);
  });
  it('asks the video tool for the same moments the window takes', () => {
    for (const d of [0.3, 3, 9.59, 9.6, 42.123, 600, 7245.5]) {
      const p = previewPlan(d, true, true);
      expect(p.starts.length * p.per).toBe(FRAMES);
      const asked = p.starts.flatMap((s) => Array.from({ length: p.per }, (_, i) => s + i * p.step));
      // (The last frames of a short video are held a moment earlier, as the tool does by itself.)
      frameTimes(d).forEach((t, i) => expect(Math.abs(t - asked[i])).toBeLessThan(0.051));
      expect({ starts: p.starts, piece: p.piece }).toEqual(tinyPieces(d));
    }
  });
  it('finds each frame in the strip', () => {
    expect(framePosition(0)).toBe('0% 0%');
    expect(framePosition(7)).toBe('100% 0%');
    expect(framePosition(47)).toBe('100% 100%');
  });
  it('rests between two clips while something is watched, shortly for a tile you look at', () => {
    expect(restAfter(3000, false, false)).toBe(150);
    expect(restAfter(3000, true, true)).toBe(400);
    expect(restAfter(300, true, false)).toBe(2000);
    expect(restAfter(4000, true, false)).toBe(6000);
    expect(restAfter(60_000, true, false)).toBe(15_000);
  });
});

describe("a GIF's clip made in the window", () => {
  it('keeps the timing of the GIF and goes round until it is 4 seconds long', () => {
    const c = gifFrames([80, 80, 1000]);
    expect(c.total).toBe(4640);
    expect(c.frames.slice(0, 4)).toEqual([{ index: 0, ms: 0 }, { index: 1, ms: 80 }, { index: 2, ms: 160 }, { index: 0, ms: 1160 }]);
    expect(c.frames).toHaveLength(12);
  });
  it('leaves out frames faster than 30 a second and what comes after 15 seconds', () => {
    const quick = gifFrames(Array(500).fill(20));
    expect(quick.total).toBe(10_000);
    expect(quick.frames.slice(0, 3).map((f) => f.index)).toEqual([0, 2, 4]);
    const long = gifFrames(Array(300).fill(100));
    expect(long.total).toBe(15_000);
    expect(long.frames).toHaveLength(150);
    expect(gifFrames([100])).toEqual({ frames: [], total: 0 });
  });
});
