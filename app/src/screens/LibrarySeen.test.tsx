/* eslint-disable */
// Keys reach only what is on the page: not what left it a moment ago.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { $, click, closeLibrary, drag, folder, goTo, inFolder, item, key, openLibrary, selected, sleep, tile, tiles, world } from '../testing/libraryworld';
vi.setConfig({ testTimeout: 40_000 });
const A = { kind: 'folder', id: 1 } as const;
const B = { kind: 'folder', id: 2 } as const;
beforeEach(() => {
  world.folders = [folder(1, 'Alpha'), folder(2, 'Beta')];
  world.items = [11, 12, 13, 14, 15].map((id) => item(id, 1)).concat([21, 22].map((id) => item(id, 2)));
});
afterEach(closeLibrary);

describe('what left the page', () => {
  it('isn’t selected any more: Delete after an undo takes nothing', async () => {
    await openLibrary(A);
    await drag(tile(12), $('.side-row[data-order="2"]'));
    await sleep(200);
    expect(inFolder(12)).toBe(2);
    await goTo(B);
    await click(tile(12));
    expect(selected()).toEqual([12]);
    await key('z', { ctrlKey: true });
    await sleep(400);
    expect(inFolder(12)).toBe(1);
    expect(tiles()).not.toContain(12);
    await key('Delete');
    await sleep(200);
    expect([...world.trash]).toEqual([]);
  });

  it('quick look goes on with the neighbour, not with the first of the page', async () => {
    world.items = [11, 12, 13, 14, 15].map((id) => item(id, 1, { favourite: true }));
    await openLibrary({ kind: 'favourites' });
    const order = tiles();
    await click(tile(order[2]));
    await key(' ');
    await key('f');
    await sleep(500);
    expect(tiles()).not.toContain(order[2]);
    await key('Delete');
    await sleep(300);
    expect([...world.trash]).toEqual([order[3]]);
  });
});
