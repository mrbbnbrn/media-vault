/* eslint-disable */
// What was just deleted or marked stays that way on the page while an older answer of the library is still on its way.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { calls, click, closeLibrary, folder, goTo, goToSoon, item, key, openLibrary, sleep, tile, tiles, world } from '../testing/libraryworld';
import { mock } from '../apimock';
vi.setConfig({ testTimeout: 40_000 });
const A = { kind: 'folder', id: 1 } as const;
const B = { kind: 'folder', id: 2 } as const;
const ids = (from: number, n: number) => Array.from({ length: n }, (_, i) => from + i);
// The library answers at once, but a big page takes a while to travel to the window (the answer is as the library was then).
const base = mock.call;
let travel = 0;
mock.call = (async (cmd: string, a: any) => {
  const r = await (base as any)(cmd, a);
  if (cmd === 'library_page' && a.filter && travel) await sleep(travel);
  return r;
}) as any;
beforeEach(() => {
  travel = 0;
  world.folders = [folder(1, 'Alpha'), folder(2, 'Beta')];
  world.items = ids(100, 20).map((id) => item(id, 1));
});
afterEach(closeLibrary);

describe('deleting while the page is still loading again quietly', () => {
  it('back to a folder, then Delete at once: the deleted picture stays away', async () => {
    await openLibrary(A);
    const order = tiles();
    await goTo(B);
    travel = 200;
    goToSoon(A);
    await sleep(60); // shown from memory, the quiet load is on its way
    await click(tile(order[3]));
    await key('Delete');
    await sleep(900);
    expect([...world.trash]).toEqual([order[3]]);
    expect(tiles()).not.toContain(order[3]);
  });
  it('Ctrl+Z, then Delete at once', async () => {
    await openLibrary(A);
    const order = tiles();
    await click(tile(order[3]));
    await key('Delete');
    travel = 200;
    await key('z', { ctrlKey: true });
    await sleep(60);
    await click(tile(order[6]));
    await key('Delete');
    await sleep(900);
    expect([...world.trash]).toEqual([order[6]]);
    expect(tiles()).not.toContain(order[6]);
  });
  it('moved away while loading', async () => {
    await openLibrary(A);
    const order = tiles();
    await goTo(B);
    travel = 200;
    goToSoon(A);
    await sleep(60);
    await click(tile(order[3]));
    await key('f');
    await sleep(900);
    expect(world.items.find((i) => i.id === order[3])!.favourite).toBe(true);
    // pressing F again must take it out, so the page must know that it is a favourite
    await key('f');
    await sleep(300);
    expect(calls('set_favourite').map(([, a]) => a.favourite ?? a.on)).toEqual([true, false]);
  });
});

it('Delete held down takes one picture, not the folder', async () => {
  await openLibrary(A);
  const order = tiles();
  await click(tile(order[0]));
  await key('Delete');
  for (let i = 0; i < 10; i++) await key('Delete', { repeat: true });
  await sleep(50);
  expect(world.trash.size).toBe(1);
});
