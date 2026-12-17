// Keys reach only what is on the page: not what left it a moment ago.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { $, $$, button, click, closeLibrary, drag, folder, goTo, goToSoon, inFolder, item, key, openLibrary, selected, sleep, tile, tiles, until, world } from '../testing/libraryworld';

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

  /** Delete, pressed when nothing should be selected. */
  const deleteTakesNothing = async () => {
    await sleep(50);
    expect([selected(), button('Move to')]).toEqual([[], undefined]);
    await key('Delete');
    await sleep(60);
    expect([...world.trash]).toEqual([]);
  };
  const moveTo = async (name: string) => {
    await click(button('Move to'));
    await until(() => $('.picker'));
    await click($$('.picker-row').find((r) => r.textContent.includes(name)));
    await click($$('[role=dialog] .btn-primary').find((x) => x.textContent === 'Move'));
    await until(() => !$('.picker'));
  };

  it('after Ctrl+Y took it away again', async () => {
    await openLibrary(A);
    await click(tile(12));
    await moveTo('Beta');
    await until(() => tiles().length === 4);
    await key('z', { ctrlKey: true });
    await until(() => tiles().length === 5);
    await click(tile(12));
    await key('y', { ctrlKey: true });
    await until(() => tiles().length === 4);
    await deleteTakesNothing();
    // Back again, it isn't quietly selected.
    await key('z', { ctrlKey: true });
    await until(() => tiles().length === 5);
    await deleteTakesNothing();
  });

  it('a page opened again with its old selection (another tab), when the item was moved meanwhile', async () => {
    const { armSelectionRestore } = await import('../viewmemory');
    await openLibrary(A);
    await click(tile(12));
    await click(tile(13), { ctrlKey: true });
    await goTo(B);
    world.items.find((i) => i.id === 12)!.folderId = 2;
    armSelectionRestore();
    // Shown from memory first, with the one that has left; nothing is selected until the list has come.
    world.wait.library_page = 400;
    goToSoon(A);
    await until(() => tiles().length === 5);
    await deleteTakesNothing();
    await until(() => tiles().length === 4);
    await sleep(50);
    expect(selected()).toEqual([13]);
    await key('Delete');
    await sleep(60);
    expect([...world.trash]).toEqual([13]);
  });

  it('something clicked while a filter was still loading, that the filter hides', async () => {
    world.items[2].favourite = true;
    await openLibrary(A);
    world.wait.library_page = 300;
    await click(button('Filter'));
    await click($$('.filter-pick').find((x) => x.textContent === 'Favourites'));
    await key('Escape');
    await click(tile(12));
    expect(selected()).toEqual([12]);
    await until(() => tiles().length === 1);
    await deleteTakesNothing();
  });

  it('what you did yourself took it away: the next one is selected, like after a move', async () => {
    // Moved out of the folder that is searched.
    await openLibrary({ kind: 'search', tags: [], names: ['item 1'], people: [], within: 1 });
    const order = tiles();
    await click(tile(order[1]));
    await moveTo('Beta');
    await until(() => tiles().length === 4);
    await sleep(50);
    expect([inFolder(order[1]), selected()]).toEqual([2, [order[2]]]);
    // The tag taken off in a search for it.
    world.tags = { sun: { color: null, items: [11, 13, 14], folders: [] } };
    await goTo({ kind: 'search', tags: ['sun'], names: [], people: [] });
    const [first, second] = tiles();
    await click(tile(first));
    await key('t');
    await until(() => $$('.tagwin-has button').length);
    await click($$('.tagwin-has button').find((x) => x.textContent.includes('sun')));
    await until(() => tiles().length === 2);
    await key('Escape');
    await sleep(50);
    expect(selected()).toEqual([second]);
    await key('Delete');
    await sleep(60);
    expect([...world.trash]).toEqual([second]);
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
