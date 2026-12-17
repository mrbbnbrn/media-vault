import { describe, expect, it } from 'vitest';
import { FRAMES, framePosition, frameTimes, previewPlan, tinyPieces } from './previews';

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
});
