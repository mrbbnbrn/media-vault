import { afterEach, describe, expect, it, vi } from 'vitest';
import { api } from './api';
import { isScene, sceneFor } from './splat';
import * as pictures from './picturecache';

function scene(n: number): Uint8Array {
  const b = new Uint8Array(32 + n * 20);
  b.set([0x4d, 0x56, 0x47, 0x31]);
  new DataView(b.buffer).setUint32(4, n, true);
  return b;
}

describe('Real 3D (SHARP)', () => {
  afterEach(() => vi.restoreAllMocks());

  it('knows a whole scene from a broken one', () => {
    expect(isScene(scene(3))).toBe(true);
    expect(isScene(scene(3).subarray(0, 80))).toBe(false);
    expect(isScene(scene(0))).toBe(false);
    expect(isScene(new Uint8Array(100))).toBe(false);
    expect(isScene(null)).toBe(false);
  });

  it('works one out at a time, only for the picture still wanted, and keeps it', async () => {
    let busy = 0;
    let most = 0;
    let runs = 0;
    vi.spyOn(api, 'sharpInfo').mockResolvedValue({ available: true, installed: true, problem: null, folder: '', side: 4 });
    vi.spyOn(pictures, 'pixelsOffThread').mockResolvedValue({ data: new Uint8ClampedArray(64), w: 4, h: 4 });
    vi.spyOn(api, 'sharpEstimate').mockImplementation(async () => {
      runs++;
      most = Math.max(most, ++busy);
      await new Promise((r) => setTimeout(r, 15));
      busy--;
      return scene(2);
    });
    let left = false;
    const a = sceneFor('a', () => true, () => {});
    const b = sceneFor('b', () => !left, () => {});
    const c = sceneFor('c', () => true, () => {});
    left = true; // gone on from b before its turn
    expect(await a).toHaveLength(72);
    expect(await b).toBeNull();
    expect(await c).toHaveLength(72);
    expect([runs, most]).toEqual([2, 1]);
    await sceneFor('a', () => true, () => {});
    expect(runs).toBe(2);
    // In a slideshow: only what is there.
    expect(await sceneFor('d', () => true, () => {}, false)).toBeNull();
    expect(await sceneFor('a', () => true, () => {}, false)).toHaveLength(72);
    expect(runs).toBe(2);
  });

  it('a failed one does not hold up the next', async () => {
    vi.spyOn(api, 'sharpInfo').mockResolvedValue({ available: true, installed: true, problem: null, folder: '', side: 4 });
    vi.spyOn(pictures, 'pixelsOffThread').mockResolvedValue({ data: new Uint8ClampedArray(64), w: 4, h: 4 });
    vi.spyOn(api, 'sharpEstimate').mockRejectedValueOnce(new Error('no room')).mockResolvedValue(scene(1));
    await expect(sceneFor('x', () => true, () => {})).rejects.toThrow('no room');
    expect(await sceneFor('y', () => true, () => {})).toHaveLength(52);
  });
});
