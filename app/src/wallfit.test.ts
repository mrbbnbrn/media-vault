import { describe, expect, it } from 'vitest';
import { CLIP_LONG, CLIP_STRETCH, coverNeed, longSide, THUMB_LONG, THUMB_STRETCH, tooSoft, Turns } from './wallfit';

describe('how big a wall’s pictures have to be', () => {
  it('covers the piece, whichever way it is cropped, in screen pixels', () => {
    expect(coverNeed({ w: 400, h: 200 }, 2)).toBe(400);
    expect(coverNeed({ w: 400, h: 400 }, 2)).toBe(800); // as high as the piece, so twice as wide
    expect(coverNeed({ w: 400, h: 200 }, 0.5)).toBe(800); // as wide as the piece, so twice as high
    expect(coverNeed({ w: 400, h: 200 }, 2, 1.5)).toBe(600);
    expect(coverNeed({ w: 400, h: 200 }, NaN)).toBe(400);
  });
  it('a new clip does up to 1200 px, an old small one soon doesn’t', () => {
    const clip = (need: number, has = 0, natural = 3840) => !tooSoft(need, has, CLIP_LONG, natural, CLIP_STRETCH);
    expect([clip(1200), clip(1201)]).toEqual([true, false]);
    expect([clip(500, 426), clip(640, 426)]).toEqual([true, false]);
  });
  it('a file no bigger than its copy has nothing sharper', () => {
    expect(tooSoft(1500, 480, CLIP_LONG, 480, CLIP_STRETCH)).toBe(false);
    expect(tooSoft(1500, 0, THUMB_LONG, 600, THUMB_STRETCH)).toBe(false);
    expect(tooSoft(1500, 0, THUMB_LONG, 0, THUMB_STRETCH)).toBe(true);
    expect(longSide({ width: 300, height: 900 })).toBe(900);
    expect(longSide({ width: null, height: 900 })).toBe(0);
  });
  it('decodes a few at a time, and one that fails doesn’t hold up the rest', async () => {
    const t = new Turns(2);
    let now = 0;
    let most = 0;
    const job = (k: number) => t.run(async () => {
      most = Math.max(most, ++now);
      await new Promise((r) => setTimeout(r, 1));
      now--;
      if (k === 1) throw new Error('unreadable');
      return k;
    }).catch(() => -1);
    expect(await Promise.all([0, 1, 2, 3, 4, 5].map(job))).toEqual([0, -1, 2, 3, 4, 5]);
    expect(most).toBe(2);
  });
});
