import { describe, expect, it } from 'vitest';
import type { Item } from './api';
import { makeMemories, weekYearsAgo } from './components/Memories';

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
