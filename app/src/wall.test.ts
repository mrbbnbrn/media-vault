import { describe, expect, it } from 'vitest';
import { pickWeighted, wallGrid } from './components/Wall';
import { Pointed } from './components/gridmedia';
import type { PlayItem } from './media';

const item = (key: string, weight: number): PlayItem => ({ key, name: key, added: 0, size: 1, weight, kind: 'image', src: '', thumb: null, durationMs: null, itemId: null, folderId: null, favourite: false });

describe('wall', () => {
  it('the piece you point at counts only while the mouse has just moved', () => {
    const p = new Pointed();
    p.over(3);
    expect(p.now(0)).toBeNull(); // it came along under a mouse that rests
    p.moved({ clientX: 5, clientY: 5 }, 1000);
    expect([p.now(1500), p.now(3900), p.now(4000)]).toEqual([3, 3, null]);
    p.moved({ clientX: 5, clientY: 5 }, 5000); // (the same spot: no move)
    expect(p.now(5001)).toBeNull();
    p.moved({ clientX: 6, clientY: 5 }, 6000);
    p.over(null);
    expect(p.now(6001)).toBeNull();
  });
  it('picks by weight, never weight 0, and avoids what is on the wall', () => {
    const items = [item('a', 1), item('b', 4), item('z', 0)];
    const counts: Record<string, number> = { a: 0, b: 0, z: 0 };
    for (let i = 0; i < 20000; i++) counts[pickWeighted(items, new Set())!.key]++;
    expect(counts.z).toBe(0);
    expect(counts.b / counts.a).toBeGreaterThan(3.5);
    expect(counts.b / counts.a).toBeLessThan(4.5);
    expect(pickWeighted(items, new Set(['b']))!.key).toBe('a');
    expect(pickWeighted(items, new Set(['a', 'b']))!.key).not.toBe('z'); // falls back to showing a repeat
    expect(pickWeighted([item('z', 0)], new Set())).toBeNull();
  });
  it('a long list: the same odds, looked up instead of walked through', () => {
    const items = Array.from({ length: 2000 }, (_, i) => item(`k${i}`, i === 7 ? 2000 : i === 8 ? 0 : 1));
    let seven = 0;
    for (let i = 0; i < 4000; i++) {
      const k = pickWeighted(items, new Set())!.key;
      expect(k).not.toBe('k8');
      if (k === 'k7') seven++;
    }
    expect(seven / 4000).toBeGreaterThan(0.45);
    expect(seven / 4000).toBeLessThan(0.55);
    // One that nearly always comes up is on screen already: something else.
    items[7].weight = 1e9;
    for (let i = 0; i < 20; i++) expect(pickWeighted(items, new Set(['k7']))!.key).not.toBe('k7');
    // Set to "never" meanwhile: it doesn't come up any more.
    items[7].weight = 0;
    for (let i = 0; i < 3000; i++) expect(pickWeighted(items, new Set())!.key).not.toBe('k7');
    // It doesn't walk through the list for every pick.
    let read = 0;
    const counted = items.map((i) => ({ ...i, get weight() { read++; return 1; } }));
    for (let i = 0; i < 500; i++) pickWeighted(counted, new Set(['k1']));
    expect(read).toBeLessThan(5000);
  });
  it('wall sizes', () => {
    expect(wallGrid(12)).toEqual({ cols: 4, rows: 3 });
    expect(wallGrid(20).cols * wallGrid(20).rows).toBe(20);
    expect(wallGrid(30).cols * wallGrid(30).rows).toBe(30);
  });
});

describe('wall colour flow', () => {
  it('the target follows the column order, left to right', async () => {
    const { wallColourTarget } = await import('./components/Wall');
    const pos = new Map([['a', 0.1], ['b', 0.3], ['c', 0.5], ['d', 0.7], ['e', 0.9], ['f', 0.95]]);
    const keys = ['a', 'c', 'e', 'b', 'd', 'f']; // 3 columns × 2 rows
    const p = (k: string) => pos.get(k) ?? null;
    const left = wallColourTarget(keys, 0, 3, 2, p)!;
    const right = wallColourTarget(keys, 5, 3, 2, p)!;
    expect(left).toBeLessThan(right);
    expect(wallColourTarget(['a', null], 0, 2, 1, p)).toBeNull();
  });
});
