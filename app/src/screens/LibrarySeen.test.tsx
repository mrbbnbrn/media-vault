// Keys reach only what is on the page: not what left it a moment ago.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { event, page } from '../testing/fakepage';
import { $, $$, button, calls, click, closeLibrary, cover, drag, folder, goTo, goToSoon, inFolder, item, key, openLibrary, selected, sleep, tile, tiles, undo, until, world } from '../testing/libraryworld';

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
    expect([selected(), !!button('Move to')]).toEqual([[], false]);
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

  it('the Move window: ↓ past the folders found doesn’t put the new folder into one of them, a click does', async () => {
    world.folders = [folder(1, 'Alpha'), folder(4, 'Rome 2019'), folder(5, 'Rome 2021')];
    await openLibrary(A);
    await click(tile(12));
    await click(button('Move to'));
    await until(() => $('.picker'));
    const box = $('[role=dialog] input[type=search]');
    box.value = 'Rome';
    box.dispatchEvent(event('input'));
    const last = () => $$('.picker-row').at(-1);
    await until(() => last()?.textContent.includes('New folder'));
    for (let k = 0; k < 2; k++) {
      box.dispatchEvent(event('keydown', { key: 'ArrowDown' }));
      await sleep(20);
    }
    expect([last().textContent.trim(), last().getAttribute('aria-selected')]).toEqual(['New folder “Rome”', 'true']);
    await click($$('.picker-row')[0]);
    expect(last().textContent.trim()).toBe('New folder “Rome” in “Rome 2019”');
  });

  it('a note the viewer was still saving when it closed shows in “Note…”', async () => {
    const { noteChanged } = await import('../vieweractions');
    await openLibrary(A);
    await cover(true);
    await cover(false);
    await sleep(150);
    world.items[0].note = 'from the viewer';
    const before = calls('library_page').length;
    noteChanged(world.items[0].id, 'item', null, 'from the viewer');
    await until(() => calls('library_page').length > before);
  });

  it('Ctrl+Z held down undoes one step, in quick look too', async () => {
    const done: number[] = [];
    for (let i = 0; i < 12; i++) undo.pushUndo(`n${i}`, async () => void done.push(i));
    await openLibrary(A);
    const hold = async () => {
      for (let i = 0; i < 10; i++) page.doc.activeElement.dispatchEvent(event('keydown', { key: 'z', ctrlKey: true, repeat: i > 0 }));
      await sleep(80);
    };
    await hold();
    expect(done).toEqual([11]);
    await click(tile(tiles()[0]));
    await key(' ');
    await until(() => $('.qlook'));
    await hold();
    expect(done).toEqual([11, 10]);
  });

  it('Ctrl+A with a filter takes only the items it shows, not the folders with what it hides', async () => {
    world.items = [item(11, 1, { kind: 'gif' }), item(12, 1), item(21, 2)];
    world.folders = [folder(1, 'Alpha'), folder(2, 'Inside', 1)];
    await openLibrary(A);
    await click(button('Filter'));
    await click($$('.filter-pick').find((x) => x.textContent === 'GIFs'));
    await key('Escape');
    await until(() => tiles().length === 1);
    await key('a', { ctrlKey: true });
    expect(selected()).toEqual([11]);
    await key('Delete');
    await until(() => world.trash.size);
    expect([[...world.trash], $('[role=dialog]')]).toEqual([[11], null]);
  });

  const inQuickLook = () => $('.qlook-bar b')?.textContent;
  it('quick look with a filter: F takes it off the page, and it goes on with the one that took its place', async () => {
    await openLibrary(A);
    await click(button('Filter'));
    await click($$('.filter-pick').find((x) => x.textContent === 'Not favourites'));
    await key('Escape');
    const order = tiles();
    await click(tile(order[2]));
    await key(' ');
    await until(inQuickLook);
    await key('f');
    await until(() => tiles().length === 4);
    await sleep(50);
    expect([inQuickLook(), selected()]).toEqual([`item ${order[3]}.jpg`, [order[3]]]);
    // At the end: the one before. Nothing left: it closes.
    await key('ArrowRight');
    expect(inQuickLook()).toBe(`item ${order[4]}.jpg`);
    await key('f');
    await until(() => tiles().length === 3);
    await sleep(50);
    expect(inQuickLook()).toBe(`item ${order[3]}.jpg`);
    for (let n = 2; n >= 0; n--) {
      await key('f');
      await until(() => tiles().length === n);
      await sleep(50);
    }
    expect($('.qlook')).toBeNull();
  });

  it('quick look after Delete, Ctrl+Z, back to it, Ctrl+Y: the neighbour, not the first', async () => {
    await openLibrary(A);
    const order = tiles();
    await click(tile(order[2]));
    await key(' ');
    await until(inQuickLook);
    await key('Delete');
    await until(() => tiles().length === 4);
    await key('z', { ctrlKey: true });
    await until(() => tiles().length === 5);
    await key('ArrowLeft');
    expect(inQuickLook()).toBe(`item ${order[2]}.jpg`);
    await key('y', { ctrlKey: true });
    await until(() => tiles().length === 4);
    await sleep(50);
    expect(inQuickLook()).toBe(`item ${order[3]}.jpg`);
  });

  it('quick look: a key pressed before the next one is drawn acts on nothing', async () => {
    await openLibrary(A);
    const order = tiles();
    await click(tile(order[1]));
    await key(' ');
    await until(inQuickLook);
    for (const k of ['Delete', 'Delete', 'f']) page.doc.activeElement.dispatchEvent(event('keydown', { key: k }));
    await sleep(100);
    expect([[...world.trash], calls('delete_items').length, calls('set_favourite').length]).toEqual([[order[1]], 1, 0]);
    expect(inQuickLook()).toBe(`item ${order[2]}.jpg`);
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
