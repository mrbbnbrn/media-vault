import { describe, expect, it } from 'vitest';
import type { Item } from './api';
import { makeMemories, todays, weekYearsAgo } from './components/Memories';

const at = (y: number, m: number, d: number) => Math.floor(new Date(y, m - 1, d, 15).getTime() / 1000);
let id = 0;
const item = (takenAt: number, more: Partial<Item> = {}): Item => ({ id: ++id, kind: 'image', takenAt, views: 0, favourite: false, folderId: 1, deletedAt: null, ...more }) as Item;

describe('Memories: this week in earlier years', () => {
  it('goes over New Year in both directions', () => {
    const ago = (t: [number, number, number], n: [number, number, number]) => weekYearsAgo(new Date(...[t[0], t[1] - 1, t[2]] as const), new Date(...[n[0], n[1] - 1, n[2]] as const));
    expect(ago([2023, 12, 30], [2026, 1, 1])).toBe(2); // last New Year but one
    expect(ago([2024, 1, 2], [2025, 12, 30])).toBe(2);
    expect(ago([2025, 12, 30], [2026, 1, 1])).toBeNull(); // two days ago is no memory
    expect(ago([2025, 1, 2], [2026, 1, 1])).toBe(1);
    expect(ago([2025, 1, 5], [2026, 1, 1])).toBeNull();
    expect(ago([2022, 7, 10], [2026, 7, 13])).toBe(4);
    expect(ago([2022, 7, 9], [2026, 7, 13])).toBeNull();
    expect(ago([2026, 7, 11], [2026, 7, 13])).toBeNull();
  });
  it('puts both sides of New Year in one memory', () => {
    const all = [item(at(2024, 12, 30)), item(at(2024, 12, 31)), item(at(2025, 1, 1)), item(at(2025, 1, 2)), item(at(2025, 12, 31))];
    const m = makeMemories(all, [], [], new Date(2026, 0, 1));
    expect(m.map((x) => x.title)).toEqual(['This week, a year ago']);
    expect(m[0].items.map((i) => i.takenAt)).toEqual([at(2024, 12, 30), at(2024, 12, 31), at(2025, 1, 1), at(2025, 1, 2)]);
  });
});

describe('Memories: every day something else', () => {
  const on = (k: number) => new Date(2026, 9, 1 + k);
  /** 12 pictures of each of these months. */
  const months = (list: number[], more: Partial<Item> = {}) => list.flatMap((m) => Array.from({ length: 12 }, (_, i) => item(at(2020, m, 3 + i), more)));

  it('takes turns so that everything comes up', () => {
    const list = Array.from({ length: 11 }, (_, i) => i);
    const seen = new Set<number>();
    for (let d = 100; d < 104; d++) for (const x of todays(list, 3, d)) seen.add(x);
    expect(seen.size).toBe(11);
    expect(todays([1, 2], 8, 5)).toEqual([1, 2]);
  });
  it('people, seasons, favourite months and quiet folders all get their day', () => {
    const people = Array.from({ length: 20 }, (_, i) => ({ folder: { id: 100 + i, name: `P${i}` } as never, items: months([1, 4, 7, 10]) }));
    const folders = Array.from({ length: 6 }, (_, i) => ({ id: i + 1, name: `F${i + 1}` }) as never);
    const all = folders.flatMap((_, i) => months([i + 1], { folderId: i + 1, favourite: true, views: i }));
    const titles = (k: number) => makeMemories(all, people, folders, on(k)).map((m) => m.title);
    expect(titles(0)).toEqual(titles(0));
    expect(titles(0).filter((t) => /^P/.test(t))).toHaveLength(16);
    expect(titles(1)).not.toEqual(titles(0));
    const month = new Set<string>();
    for (let k = 0; k < 30; k++) titles(k).forEach((t) => month.add(t));
    const count = (re: RegExp) => [...month].filter((t) => re.test(t)).length;
    expect(count(/^P/), 'every season of every person').toBe(80);
    expect(count(/^Favourites of/)).toBe(6);
    // Only the folders opened least are asked about.
    expect([...month].filter((t) => t.startsWith('Remember')).sort()).toEqual(['Remember “F1”?', 'Remember “F2”?', 'Remember “F3”?']);
  });
});

describe('Memories: big folders', () => {
  it('a folder of 60,000 is grouped at once', () => {
    const all = Array.from({ length: 60_000 }, (_, i) => item(at(2020, 5, 1) + i, { favourite: true }));
    const t0 = performance.now();
    const m = makeMemories(all, [], [{ id: 1, name: 'A' } as never], new Date(2026, 10, 1));
    // (It took many seconds when every item copied the list.)
    expect(performance.now() - t0).toBeLessThan(3000);
    expect(m.map((x) => x.items.length)).toEqual([60_000, 60_000]);
  }, 60_000);
});
