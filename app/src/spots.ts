// Several multi-screen windows with the same things: each starts at a place of its own.

import { sorted, type Entry, type Order } from './playlist';

/**
 * Where a window starts so it is far from the ones that show the same (`taken`: where they are).
 * In an order of its own (name, date…): the middle of the widest stretch without a window. In a
 * random order: any item that isn't on screen.
 */
export function freeSpot<T extends Entry>(items: T[], order: Order, taken: string[], rnd = Math.random): string | undefined {
  if (!items.length) return undefined;
  if (order === 'shuffle' || order === 'random' || order === 'weighted') {
    const there = new Set(taken);
    // (Never one that is set to never come up.)
    const all = items.filter((i) => order !== 'weighted' || (i.weight ?? 1) > 0);
    const free = all.filter((i) => !there.has(i.key));
    const from = free.length ? free : all;
    return from[Math.floor(rnd() * from.length)]?.key;
  }
  const list = sorted(items, order);
  const place = new Map(list.map((i, k) => [i.key, k]));
  const at = [...new Set(taken.map((k) => place.get(k)).filter((k): k is number => k != null))].sort((a, b) => a - b);
  if (!at.length) return list[0].key;
  // (Round the end: the list starts over.)
  let best = { from: at[0], gap: 0 };
  at.forEach((k, i) => {
    const gap = (at[i + 1] ?? at[0] + list.length) - k;
    if (gap > best.gap) best = { from: k, gap };
  });
  return list[(best.from + Math.floor(best.gap / 2)) % list.length].key;
}
