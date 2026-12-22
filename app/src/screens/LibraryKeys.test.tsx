// What the keys act on, and whether undo tells the truth (the real screen over a made-up vault).

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  $, $$, button, calls, click, closeLibrary, drag, folder, goTo, goToSoon, heading, inFolder, item, key, mockEmit, openLibrary, problems, selected, sleep, tile, tiles,
  undo, until, world,
} from '../testing/libraryworld';
import { event } from '../testing/fakepage';
import { importAsked } from '../jobs';

vi.setConfig({ testTimeout: 40_000 });
const A = { kind: 'folder', id: 1 } as const;
const B = { kind: 'folder', id: 2 } as const;
const C = { kind: 'folder', id: 3 } as const;
const toast = () => $('.undo-toast')?.textContent ?? '';
const bar = () => $$('b').map((b) => b.textContent).filter((t: string) => /^(“|\d+ (item|folder))/.test(t));
const undoKey = () => key('z', { ctrlKey: true });

beforeEach(() => {
  world.folders = [folder(1, 'Alpha'), folder(2, 'Beta'), folder(3, 'Gamma')];
  world.items = [item(11, 1), item(12, 1), item(13, 1), item(14, 1), item(21, 2), item(22, 2)];
});
afterEach(closeLibrary);

describe('Ctrl + click as the first pick in a folder', () => {
  it('takes only what was clicked, not the folder around it', async () => {
    await openLibrary(A);
    await click(tile(11), { ctrlKey: true });
    await click(tile(12), { ctrlKey: true });
    expect(bar()).toContain('2 items');
    await key('t');
    await until(() => calls('tags_of_items').length);
    expect([...calls('tags_of_items')[0][1].ids].sort()).toEqual([11, 12]);
    await click(button('Done'));
    await key('x', { ctrlKey: true });
    expect(toast()).toContain('Cut 2 items:');
    await key('Delete');
    await until(() => world.trash.size);
    expect([[...world.trash].sort(), world.folders.length, $('[role=dialog]')]).toEqual([[11, 12], 3, null]);
  });

  it('on a folder card: that folder, not the one it is in', async () => {
    world.folders.push(folder(4, 'Inside', 1));
    await openLibrary(A);
    await click($('.fcard[data-card="4"]'), { ctrlKey: true });
    expect(bar()).toEqual(['“Inside”']);
  });
});

describe('while the next folder loads', () => {
  it('no key acts on the pictures of the one that was left', async () => {
    await openLibrary(A);
    world.wait.library_page = 400;
    goToSoon(B);
    await sleep(60);
    expect([heading(), tiles().includes(11)]).toEqual(['Beta', true]);
    await key('a', { ctrlKey: true });
    await key('ArrowRight');
    await key('Delete');
    await key('f');
    expect([selected(), [...world.trash], calls('set_favourite')]).toEqual([[], [], []]);
    await until(() => tiles().includes(21));
    await key('a', { ctrlKey: true });
    expect(selected().sort()).toEqual([21, 22]);
  });
});

describe('undo', () => {
  it('that failed can be tried again', async () => {
    await openLibrary(A);
    await drag(tile(11), $('.side-row[data-order="2"]'));
    world.fails.move_items = 'The library is busy';
    await undoKey();
    await until(problems);
    expect(inFolder(11)).toBe(2);
    delete world.fails.move_items;
    await undoKey();
    await until(() => inFolder(11) === 1);
  });

  it('of a move out of several folders: one that is gone doesn’t stop the others, and it is said', async () => {
    await openLibrary({ kind: 'all' });
    await key('a', { ctrlKey: true });
    await drag(tile(11), $('.side-row[data-order="3"]'));
    await until(() => world.items.every((i) => i.folderId === 3));
    world.folders = world.folders.filter((f) => f.id !== 1);
    await undoKey();
    await until(() => toast().includes('Undone'));
    expect([inFolder(11), inFolder(21), inFolder(22)]).toEqual([3, 2, 2]);
    expect(toast()).toContain('4 items stay where they are: their old folder is gone');
  });

  it('of a delete: says what was deleted for good since, and brings back the rest', async () => {
    await openLibrary(A);
    await click(tile(11));
    await click(tile(12), { ctrlKey: true });
    await key('Delete');
    await until(() => world.trash.size === 2);
    world.items = world.items.filter((i) => i.id !== 11);
    await undoKey();
    await until(() => toast().includes('Undone'));
    expect(toast()).toContain('1 item was deleted for good');
    expect(world.trash.has(12)).toBe(false);
  });

  it('of a delete with nothing left: never says “Undone”, and the step is gone', async () => {
    await openLibrary(A);
    await click(tile(12));
    await key('f');
    await until(() => undo.peekUndo());
    await click(tile(11));
    await key('Delete');
    await until(() => world.trash.has(11));
    world.items = world.items.filter((i) => i.id !== 11);
    await undoKey();
    await until(problems);
    expect(problems()).toContain('deleted for good');
    expect(toast()).not.toContain('Undone');
    expect(undo.peekUndo()?.label).toBe('Added 1 item to favourites');
  });

  it('of a paste: back to where it was then, not where it was cut', async () => {
    await openLibrary(A);
    await click(tile(11));
    await key('x', { ctrlKey: true });
    await drag(tile(11), $('.side-row[data-order="2"]'));
    await goTo(C);
    await key('v', { ctrlKey: true });
    await until(() => inFolder(11) === 3);
    await undoKey();
    await until(() => inFolder(11) !== 3);
    expect(inFolder(11)).toBe(2);
  });
});

it('“Main folders” is kept for the next time', async () => {
  world.folders.push(folder(4, 'Inside', 1));
  await openLibrary({ kind: 'folders' });
  expect($$('.fcard')).toHaveLength(4);
  await click(button('Main folders'));
  expect($$('.fcard')).toHaveLength(3);
  await until(() => world.ui.views?.includes('everyFolder'));
  expect(JSON.parse(world.ui.views).folders.everyFolder).toBe(false);
});

it('All folders: the size says how many stand in a row', async () => {
  await openLibrary({ kind: 'folders' });
  const drawn = Number(/repeat\((\d+)/.exec($('.fgrid').style.gridTemplateColumns)![1]);
  expect($('.lib-head label').textContent).toBe(`Size · ${drawn} per row`);
});

describe('the page isn’t asked for again as a whole', () => {
  /** How often all items of the page were asked for. */
  const whole = () => calls('query_items').length + calls('library_page').filter(([, a]) => a.filter).length;
  const rename = async (id: number, name: string) => {
    await click(tile(id));
    await key('F2');
    await until(() => $('[role=dialog] input'));
    $('[role=dialog] input').value = name;
    $('[role=dialog] input').dispatchEvent(event('input'));
    $('[role=dialog] form').dispatchEvent(event('submit'));
    await until(() => !$('[role=dialog]'));
    await sleep(30);
  };
  const tagIt = async (id: number, tag: string) => {
    await click(tile(id));
    await key('t');
    await until(() => button(tag));
    await click(button(tag));
    await until(() => world.tags[tag].items.includes(id));
    await sleep(50);
  };

  it('for a tag, but in a search for it the page follows', async () => {
    world.tags = { sea: { color: null, items: [21], folders: [] } };
    await openLibrary({ kind: 'all' });
    const was = whole();
    await tagIt(11, 'sea');
    expect(whole()).toBe(was);
    await click(button('Done'));
    await goTo({ kind: 'search', tags: ['sea'], names: [], people: [] });
    expect([...tiles()].sort()).toEqual([11, 21]);
    await click(tile(11));
    await key('t');
    await until(() => button('Done') && $('.tagwin-has .chip'));
    await click($('.tagwin-has .chip'));
    await until(() => tiles().length === 1);
  });

  it('for a new name, which shows and is sorted in; in a search it can leave the page', async () => {
    world.ui.views = JSON.stringify({ f1: { sort: 'nameAsc' } });
    await openLibrary(A);
    expect(tiles()).toEqual([11, 12, 13, 14]);
    const was = whole();
    await rename(11, 'zebra');
    await until(() => tiles().at(-1) === 11);
    expect([whole() - was, world.items[0].name.startsWith('zebra')]).toEqual([0, true]);
    await goTo({ kind: 'search', tags: [], names: ['zebra'], people: [] });
    expect(tiles()).toEqual([11]);
    await rename(11, 'horse');
    await until(() => !tiles().length);
  });
});

describe('quick sort', () => {
  const box = () => $('.qsort-search input');
  const press = async (k: string, o = {}) => {
    box().dispatchEvent(event('keydown', { key: k, ...o }));
    await sleep(30);
  };
  const type = async (text: string) => {
    box().value = text;
    box().dispatchEvent(event('input'));
    await sleep(20);
  };
  const send = async (to: string) => {
    await type(to);
    await until(() => $('.qsort-results .menu-item'));
    const was = calls('move_items').length;
    await press('Enter');
    await until(() => calls('move_items').length > was && !$('.qsort-results'), 'it is sent');
  };
  const name = () => $('.qsort-name')?.textContent;
  const openIt = async () => {
    await click(button('Quick sort'));
    await until(name);
  };
  const pickAll = async () => {
    await openLibrary(A);
    await key('a', { ctrlKey: true });
    await openIt();
  };

  it('Undo and “Do it again” on the message bring the picture back into the list, and take it out again', async () => {
    await pickAll();
    await send('beta');
    expect(name()).toBe('item 12.jpg');
    await until(() => $('.undo-toast'));
    await click($('.undo-toast .btn'));
    await until(() => name() === 'item 11.jpg');
    expect([inFolder(11), $('.qsort-head').textContent.includes('1 of 4')]).toEqual([1, true]);
    await until(() => button('Do it again'));
    await click(button('Do it again'));
    await until(() => name() === 'item 12.jpg');
    expect([inFolder(11), $('.qsort-head').textContent.includes('1 of 3')]).toEqual([2, true]);
  });

  it('for what is selected; at the end it goes on with what was skipped, until nothing is left', async () => {
    await pickAll();
    expect($('.qsort-head').textContent).toContain('4 items');
    await press('ArrowRight');
    await press('ArrowRight');
    await press('Delete');
    await until(() => name() === 'item 14.jpg');
    await send('beta'); // (the last one)
    expect([name(), $('.qsort-head').textContent.includes('1 of 2')]).toEqual(['item 11.jpg', true]);
    expect($('.qsort-note').textContent).toContain('now the 2 you skipped');
    await send('beta');
    expect(name()).toBe('item 12.jpg');
    await press('Delete');
    await until(() => $('.qsort-stage').textContent.includes('All sorted'));
  });

  it('an import that ends meanwhile: Ctrl+Z is about the picture you sent, not the import', async () => {
    importAsked(5);
    await sleep(5);
    await pickAll();
    await send('beta');
    mockEmit('import-done', { job: 5, imported: 2, duplicates: 0, skippedCount: 0, failed: [], bytes: 5, seconds: 1, cancelled: false, folders: 1, folder: 2, ids: [21, 22] } as any);
    await sleep(30);
    await press('z', { ctrlKey: true });
    await until(() => inFolder(11) === 1 && name() === 'item 11.jpg');
    expect([calls('import_undo'), world.trash.size]).toEqual([[], 0]);
    // One that was started here is not undone in place of a picture either.
    await send('beta');
    importAsked(6);
    mockEmit('import-done', { job: 6, imported: 1, duplicates: 0, skippedCount: 0, failed: [], bytes: 5, seconds: 1, cancelled: false, folders: 1, folder: 2, ids: [21] } as any);
    await sleep(30);
    await press('z', { ctrlKey: true });
    expect($('.qsort-note').textContent).toContain('First comes “Imported 1 item”');
    expect([calls('import_undo'), inFolder(11)]).toEqual([[], 2]);
  });

  it('Enter alone: the same folder again, but not for a picture that has only just appeared', async () => {
    await pickAll();
    await press('Enter');
    expect(calls('move_items')).toHaveLength(0);
    await type('beta');
    await until(() => $('.qsort-results .menu-item'));
    const enter = () => box().dispatchEvent(event('keydown', { key: 'Enter' }));
    enter();
    // (Again as soon as the next one is there, however slow this PC is now.)
    while (name() !== 'item 12.jpg') await sleep(1);
    enter();
    await sleep(100);
    expect(calls('move_items')).toHaveLength(1);
    expect(box().getAttribute('placeholder')).toContain('“Beta” again');
    await sleep(400);
    await press('Enter');
    await until(() => name() === 'item 13.jpg');
    expect([inFolder(11), inFolder(12), inFolder(13)]).toEqual([2, 2, 1]);
    await sleep(400);
    await type('#sea');
    enter();
    while (!world.tags.sea || $('.qsort-results')) await sleep(1);
    enter(); // (pressed twice: it is tagged, not sent on)
    await sleep(100);
    expect(name()).toBe('item 13.jpg');
    await press('z', { ctrlKey: true });
    await until(() => !world.tags.sea);
    await press('z', { ctrlKey: true });
    await until(() => name() === 'item 12.jpg');
    await sleep(400);
    await press('Enter');
    expect(inFolder(12)).toBe(1);
  });

  it('the numbered folders: last used first, they keep their numbers, a new one gets the next', async () => {
    world.ui.moveRecent = JSON.stringify([3]);
    world.ui.moveStats = JSON.stringify({ 2: 9, 3: 1 });
    await pickAll();
    const chips = () => $$('.qchip').map((b) => b.textContent);
    expect(chips()).toEqual(['1 Gamma', '2 Beta']);
    await press('2', { ctrlKey: true, code: 'Digit2' });
    await until(() => name() === 'item 12.jpg');
    expect(inFolder(11)).toBe(2);
    await send('Summer');
    expect(chips()).toEqual(['1 Gamma', '2 Beta', '3 Summer']);
    await press('3', { ctrlKey: true, code: 'Digit3' });
    await until(() => name() === 'item 14.jpg');
    expect(inFolder(13)).toBe(world.folders.find((f) => f.name === 'Summer')!.id);
  });

  it('a new folder is made beside the one that is sorted', async () => {
    world.folders.push(folder(4, 'Inside', 1));
    world.items.push(item(41, 4), item(42, 4));
    await openLibrary({ kind: 'folder', id: 4 });
    $('.side-row[data-order="4"]').dispatchEvent(event('contextmenu', { clientX: 5, clientY: 5 }));
    await until(() => button('Quick sort'));
    await openIt();
    await type('Summer');
    expect($('.qsort-results').textContent).toContain('in Alpha');
    await press('Enter');
    await until(() => world.folders.some((f) => f.name === 'Summer'));
    expect(world.folders.find((f) => f.name === 'Summer')!.parentId).toBe(1);
  });

  it('“Not in a folder” says how many wait there, and has its button', async () => {
    world.items.push(item(51, null), item(52, null));
    await openLibrary({ kind: 'folder', id: null });
    await until(() => $('[data-drop="folder:top"] .count'));
    expect($('[data-drop="folder:top"] .count').textContent).toBe('2');
    await openIt();
    expect([name(), $('.qsort-head').textContent.includes('Not in a folder'), $('.qsort-head input')]).toEqual(['item 51.jpg', true, null]);
    await send('beta');
    expect(inFolder(51)).toBe(2);
  });

  it('“Recently added” has it too, for what shows', async () => {
    await openLibrary({ kind: 'recent' });
    await openIt();
    expect($('.qsort-head').textContent).toMatch(/Recently added.*1 of 6/);
  });
});
