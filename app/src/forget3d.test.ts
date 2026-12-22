// 3D made from a picture that was turned (or after the vault locked) is never
// used or saved; a failure isn't kept as an answer.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { api, mediaUrl, type DepthMap } from './api';
import { applyDepthSetup, depthOf, forgetDepth, knownDepth, setDepthCompute, type DepthSetup } from './depth';
import { notePictures } from './derived';
import * as inpaint from './inpaint';
import { picturePixels, setPixelReader } from './layerpixels';
import { modelFill } from './looklayers';
import { noteItemsChanged } from './media';
import { lockListeners } from './mockbus';
import { plateFor } from './plate';

const FAST: DepthSetup = { model: 'v2-small', side: 518, detail: 'standard' };
const map = (v: number): DepthMap => ({ w: 1, h: 1, data: new Uint8Array([v]) });
const tick = () => new Promise((r) => setTimeout(r, 5));

beforeEach(() => {
  applyDepthSetup(FAST);
  notePictures([{ kind: 'image', src: mediaUrl(7), itemId: 7 }]);
  vi.spyOn(api, 'derivedGet').mockResolvedValue(null);
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
  setDepthCompute(null);
  setPixelReader(null);
  forgetDepth();
  applyDepthSetup(null);
});

describe('3D data after a saved rotation', () => {
  it('a depth map made from the picture before it was turned is neither kept nor saved', async () => {
    const put = vi.spyOn(api, 'derivedPut').mockResolvedValue(undefined as never);
    let finish: (m: DepthMap) => void = () => {};
    let asked = 0;
    setDepthCompute(() => {
      asked++;
      return new Promise((r) => (finish = r));
    });
    const src = mediaUrl(7);
    const p = depthOf(src, true);
    await tick();
    // The turned copy takes the file's place while the model is still on the old one.
    noteItemsChanged(true);
    finish(map(1));
    await tick();
    expect(put).not.toHaveBeenCalled();
    expect(knownDepth(src)).toBeUndefined();
    // Still wanted: made again from the turned picture, and saved.
    finish(map(2));
    expect((await p)?.data[0]).toBe(2);
    expect(asked).toBe(2);
    await tick();
    expect(put).toHaveBeenCalledTimes(1);
    // Turned back with undo: forgotten again. Other changes (a move, a favourite) forget nothing.
    noteItemsChanged();
    expect(knownDepth(src)).not.toBeUndefined();
    noteItemsChanged(true);
    expect(knownDepth(src)).toBeUndefined();
  });

  it('the pixels kept for the layers go too, and on lock', async () => {
    let reads = 0;
    setPixelReader(async (_s, w, h) => {
      reads++;
      return { data: new Uint8ClampedArray(w * h * 4), w, h };
    });
    await Promise.all([picturePixels('a', 4, 4), picturePixels('a', 4, 4)]);
    await picturePixels('a', 4, 4);
    expect(reads).toBe(1); // plate, subject layer, packing and the border read it once
    noteItemsChanged(true);
    await picturePixels('a', 4, 4);
    expect(reads).toBe(2);
    for (const f of lockListeners) f('manual' as never);
    await picturePixels('a', 4, 4);
    expect(reads).toBe(3);
  });

  it('one that could not be read is asked for again', async () => {
    let reads = 0;
    setPixelReader(async () => (++reads === 1 ? null : { data: new Uint8ClampedArray(4), w: 1, h: 1 }));
    expect(await picturePixels('b', 1, 1)).toBeNull();
    expect(await picturePixels('b', 1, 1)).not.toBeNull();
  });
});

describe('3D data that failed', () => {
  it('a depth map that failed is tried again later, not remembered as none', async () => {
    let calls = 0;
    const now = vi.spyOn(Date, 'now').mockReturnValue(1_000_000);
    setDepthCompute(async () => {
      if (++calls === 1) throw new Error('the graphics card is full');
      return map(9);
    });
    expect(await depthOf('x.jpg', true)).toBeNull();
    expect(knownDepth('x.jpg')).toBeUndefined();
    // Not right away (a picture that can't be read would be asked for over and over)…
    expect(await depthOf('x.jpg', true)).toBeNull();
    expect(calls).toBe(1);
    // …but after a while.
    now.mockReturnValue(1_061_000);
    expect((await depthOf('x.jpg', true))?.data[0]).toBe(9);
  });

  it('a border whose fill model failed is not saved as that model’s', async () => {
    const pack = vi.spyOn(inpaint, 'inpaintPack').mockResolvedValue({ available: true, model: 'lama', inputSide: 2 } as never);
    const input = async () => ({ rgba: new Uint8Array(16), hole: new Uint8Array(4) });
    const run = vi.spyOn(api, 'inpaintEstimate').mockRejectedValueOnce(new Error('out of memory'));
    expect(await modelFill('lama', input)).toEqual({ fill: null, asAsked: false, failed: true });
    run.mockResolvedValueOnce({ w: 2, h: 2, data: new Uint8Array(16) });
    expect(await modelFill('lama', input)).toMatchObject({ asAsked: true, failed: false });
    // Plain edges need no painting: Simple's border is what the model's would be, so it's saved.
    expect(await modelFill('lama', async () => null)).toEqual({ fill: null, asAsked: true, failed: false });
    // Not installed: shown with Simple, never saved under the model's name.
    pack.mockResolvedValue({ available: false } as never);
    expect(await modelFill('lama', input)).toEqual({ fill: null, asAsked: false, failed: false });
  });

  it('a plate whose fill model failed shows with Simple, is not saved and gets another try', async () => {
    const put = vi.spyOn(api, 'derivedPut').mockResolvedValue(undefined as never);
    vi.spyOn(inpaint, 'inpaintPack').mockResolvedValue({ available: true, model: 'lama', inputSide: 8 } as never);
    const pc = await import('./picturecache');
    const pixels = async (_s: string, w: number, h: number) => ({ data: new Uint8ClampedArray(w * h * 4).fill(90), w, h });
    vi.spyOn(pc, 'pixelsOffThread').mockImplementation(pixels);
    setPixelReader(pixels);
    const run = vi.spyOn(api, 'inpaintEstimate').mockRejectedValueOnce(new Error('out of memory'));
    const mask = { w: 16, h: 16, data: Uint8Array.from({ length: 256 }, (_, i) => (i % 16 > 5 && i % 16 < 10 && i > 80 && i < 176 ? 255 : 0)) };
    const req = { src: mediaUrl(7), w: 16, h: 16, mask, depth: map(100), model: 'lama', save: { id: 7, tag: 't', wait: true } };
    const first = await plateFor('k', req);
    expect(first?.failed).toBe(true);
    expect(put).not.toHaveBeenCalled();
    run.mockResolvedValue({ w: 8, h: 8, data: new Uint8Array(8 * 8 * 4).fill(40) });
    const second = await plateFor('k', req);
    expect(second?.model).toBe('lama');
    expect(put).toHaveBeenCalledTimes(1);
    expect(await plateFor('k', req)).toBe(second);
  });

  it('a plate asked for ahead goes first once its picture is on screen', async () => {
    let come: (v: never) => void = () => {};
    vi.spyOn(inpaint, 'inpaintPack').mockReturnValueOnce(new Promise((r) => (come = r))).mockResolvedValue({ available: true, model: 'lama', inputSide: 8 } as never);
    const pc = await import('./picturecache');
    const pixels = async (_s: string, w: number, h: number) => ({ data: new Uint8ClampedArray(w * h * 4).fill(90), w, h });
    vi.spyOn(pc, 'pixelsOffThread').mockImplementation(pixels);
    setPixelReader(pixels);
    const run = vi.spyOn(api, 'inpaintEstimate').mockResolvedValue({ w: 8, h: 8, data: new Uint8Array(8 * 8 * 4).fill(40) });
    run.mockClear();
    const mask = { w: 16, h: 16, data: new Uint8Array(256).fill(255, 90, 150) };
    const req = { src: mediaUrl(8), w: 16, h: 16, mask, depth: map(100), model: 'lama' };
    const ahead = plateFor('ahead', { ...req });
    expect(plateFor('ahead', { ...req, urgent: true })).toBe(ahead);
    await plateFor('other', { ...req });
    come({ available: true, model: 'lama', inputSide: 8 } as never);
    await ahead;
    expect(run.mock.calls.map((c) => c[0].urgent)).toEqual([false, true]);
  });
});
