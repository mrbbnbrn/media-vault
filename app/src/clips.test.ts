import { expect, it } from 'vitest';
import { GIF_MAX_FRAMES, gifDelays, gifPlan } from './clips';

it('a GIF keeps the pace of the video, and a long one its end', () => {
  for (const fps of [10, 15, 20, 25]) expect(gifDelays(fps * 4, fps).reduce((a, b) => a + b, 0)).toBe(4000);
  expect(gifDelays(3, 15)).toEqual([70, 60, 70]);
  expect(gifPlan(4, 15)).toEqual({ seconds: 4, frames: 60, fps: 15 });
  const long = gifPlan(20, 25);
  expect(long).toEqual({ seconds: 20, frames: GIF_MAX_FRAMES, fps: 20 });
  const odd = gifPlan(18.7, 25);
  expect(gifDelays(odd.frames, odd.fps).reduce((a, b) => a + b, 0)).toBe(18_700);
});
