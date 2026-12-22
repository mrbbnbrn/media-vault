import { expect, it } from 'vitest';
import { freeSpot } from './spots';

const items = Array.from({ length: 12 }, (_, i) => ({ key: `k${i}`, name: `${i}`, added: i, size: 1 }));

it('windows with the same things start far from each other', () => {
  const taken = ['k2'];
  for (let i = 0; i < 3; i++) taken.push(freeSpot(items, 'nameAsc', taken)!);
  expect(taken).toEqual(['k2', 'k8', 'k5', 'k11']);
  expect(freeSpot(items, 'nameAsc', [])).toBe('k0');
  expect(freeSpot([], 'nameAsc', ['k1'])).toBeUndefined();
  expect(freeSpot(items.slice(0, 1), 'nameAsc', ['k0'])).toBe('k0'); // (only one there is)
});

it('in a random order: any that is not on screen, never one that never comes up', () => {
  const shown = items.slice(1).map((i) => i.key);
  expect(freeSpot(items, 'shuffle', shown)).toBe('k0');
  const never = items.map((i, k) => ({ ...i, weight: k === 4 ? 1 : 0 }));
  expect(freeSpot(never, 'weighted', [])).toBe('k4');
});
