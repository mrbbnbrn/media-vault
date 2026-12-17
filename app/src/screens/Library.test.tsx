// What the library window does, with the real screen over a made-up vault
// (testing/libraryworld.tsx). Mostly about things ending up where they belong:
// undo, drags, answers that arrive late, what is selected and shown afterwards.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  $, $$, button, calls, click, closeLibrary, cover, drag, folder, goTo, goToSoon, heading, inFolder, item, key, loading, mockEmit, openLibrary,
  problems, selected, sleep, tile, tiles, undo, until, viewNow, went, world,
} from '../testing/libraryworld';
import { event, page } from '../testing/fakepage';

vi.setConfig({ testTimeout: 40_000 });

const A = { kind: 'folder', id: 1 } as const;
const B = { kind: 'folder', id: 2 } as const;
const main = () => $('main');
const ids = (from: number, n: number) => Array.from({ length: n }, (_, i) => from + i);

beforeEach(() => {
  world.folders = [folder(1, 'Alpha'), folder(2, 'Beta'), folder(3, 'Gamma')];
  world.items = [item(11, 1), item(12, 1), item(13, 1, { favourite: true }), item(21, 2), item(22, 2)];
});
afterEach(closeLibrary);

describe('undo puts things back where they were', () => {
  it('cut in one folder, pasted in another', async () => {
    await openLibrary(A);
    await click(tile(11));
    await key('x', { ctrlKey: true });
    await goTo(B);
    await key('v', { ctrlKey: true });
    await until(() => inFolder(11) === 2);
    await key('z', { ctrlKey: true });
    await until(() => inFolder(11) !== 2);
    expect(inFolder(11)).toBe(1);
  });

  it('a paste that fails part way can still undo what did move', async () => {
    world.fails.move_items = 'disk full';
    await openLibrary(A);
    await click(tile(11));
    // (The folder cards are not on this page, so the folder is cut from the sidebar.)
    $('.side-row.tree[data-order="3"] .tree-name').dispatchEvent(event('click', { ctrlKey: true }));
    await sleep(10);
    await key('x', { ctrlKey: true });
    await goTo(B);
    await key('v', { ctrlKey: true });
    await until(() => world.folders.find((f) => f.id === 3)!.parentId === 2);
    expect(undo.peekUndo()?.label).toBe('Moved 1 folder to “Beta”');
    delete world.fails.move_items;
    await key('z', { ctrlKey: true });
    await until(() => world.folders.find((f) => f.id === 3)!.parentId === null);
    expect(inFolder(11)).toBe(1);
  });

  it('a new folder goes again, unless something is in it by now', async () => {
    await openLibrary(A);
    await click(button('New folder'));
    const box = $('[role=dialog] input');
    box.value = 'Delta';
    box.dispatchEvent(event('input'));
    $('[role=dialog] form').dispatchEvent(event('submit'));
    await until(() => world.folders.some((f) => f.name === 'Delta'));
    const made = world.folders.find((f) => f.name === 'Delta')!;
    await until(() => $(`.fcard.fsel[data-card="${made.id}"]`), 'the new folder is selected');
    world.items.push(item(99, made.id));
    await key('z', { ctrlKey: true });
    await until(problems, 'it says why not');
    expect(world.folders).toContain(made);
    expect(problems()).toContain('has something in it');
  });
});

describe('the Move window', () => {
  const rows = () => $$('[role=dialog] .picker-row').map((b) => b.textContent);
  const search = () => $('[role=dialog] input[type=search]');
  const type = async (text: string) => {
    search().value = text;
    search().dispatchEvent(event('input'));
    await sleep(10);
  };
  const enter = () => search().dispatchEvent(event('keydown', { key: 'Enter' }));
  const openFor = async (id: number) => {
    tile(id).dispatchEvent(event('contextmenu', { clientX: 5, clientY: 5 }));
    await until(() => $$('.menu.context > .menu-item').length);
    await click($$('.menu.context > .menu-item').find((b) => b.textContent.includes('Move to…')));
    await until(search);
  };

  it('a name that isn’t there yet: Enter makes the folder and moves there; Ctrl+Z twice takes both back', async () => {
    await openLibrary(A);
    await openFor(11);
    await type('Summer');
    expect(rows()).toEqual([' New folder “Summer”']);
    enter();
    await until(() => !search(), 'the window closes');
    const made = world.folders.find((f) => f.name === 'Summer')!;
    expect([made.parentId, inFolder(11)]).toEqual([null, made.id]);
    expect(undo.peekUndo()?.label).toBe('Moved 1 item to “Summer”');
    await key('z', { ctrlKey: true });
    await key('z', { ctrlKey: true });
    await until(() => !world.folders.some((f) => f.name === 'Summer'));
    expect(inFolder(11)).toBe(1);
  });

  it('“New folder here” makes it inside the chosen folder and chooses it; only then is anything moved', async () => {
    await openLibrary(A);
    await openFor(11);
    await click($$('[role=dialog] .picker-row').find((b) => b.textContent.includes('Beta')));
    await click(button('New folder here…'));
    const name = $('#picker-new-name');
    name.value = 'Rome';
    name.dispatchEvent(event('input'));
    $('[role=dialog] form').dispatchEvent(event('submit'));
    await until(() => $('[role=dialog] .picker-row.on')?.textContent.includes('Rome'), 'the new folder is the chosen one');
    const made = world.folders.find((f) => f.name === 'Rome')!;
    expect([made.parentId, inFolder(11)]).toEqual([2, 1]);
    enter();
    await until(() => inFolder(11) === made.id);
  });

  it('a folder that can’t be made: says why, moves nothing', async () => {
    world.fails.create_folder = 'A folder with that name is already there.';
    await openLibrary(A);
    await openFor(11);
    await type('Summer');
    enter();
    await until(() => $('[role=dialog] .error')?.textContent.includes('already there'));
    expect(calls('move_items')).toEqual([]);
  });

  it('the folders used last are on top, newest first, without the one they are in', async () => {
    await openLibrary(A);
    await drag(tile(11), $('.side-row[data-order="2"]'));
    await drag(tile(12), $('.side-row[data-order="3"]'));
    await openFor(13);
    expect($$('[role=dialog] .picker-head').map((e) => e.textContent)).toEqual([' Used last', 'All folders']);
    expect(rows().slice(0, 2).map((t) => t.trim())).toEqual(['Gamma', 'Beta']);
    enter(); // (nothing is chosen yet: nothing happens)
    await sleep(20);
    expect(search()).not.toBeNull();
    search().dispatchEvent(event('keydown', { key: 'ArrowDown' }));
    await sleep(10);
    enter();
    await until(() => inFolder(13) === 3);
  });
});

describe('redo', () => {
  const toast = () => $('.undo-toast')?.textContent ?? '';

  it('a folder made and filled: undone step by step, and done again in the same order', async () => {
    await openLibrary(A);
    await click(button('New folder'));
    const box = $('[role=dialog] input');
    box.value = 'Delta';
    box.dispatchEvent(event('input'));
    $('[role=dialog] form').dispatchEvent(event('submit'));
    await until(() => world.folders.some((f) => f.name === 'Delta'));
    const made = world.folders.find((f) => f.name === 'Delta')!.id;
    await until(() => $(`.side-row[data-order="${made}"]`));
    await drag(tile(11), $(`.side-row[data-order="${made}"]`));
    expect(inFolder(11)).toBe(made);
    await key('z', { ctrlKey: true });
    await key('z', { ctrlKey: true });
    await until(() => !world.folders.some((f) => f.id === made));
    expect(inFolder(11)).toBe(1);
    await key('y', { ctrlKey: true });
    await until(() => world.folders.some((f) => f.id === made));
    await key('Z', { ctrlKey: true, shiftKey: true });
    await until(() => inFolder(11) === made);
    await until(() => toast().includes('Done again: Moved 1 item to “Delta”'));
    await key('y', { ctrlKey: true });
    await until(() => toast().includes('Nothing to do again'));
    await key('z', { ctrlKey: true });
    await until(() => inFolder(11) === 1);
  });

  it('a delete done again goes to the trash, never for good', async () => {
    await openLibrary(A);
    await click(tile(11));
    await key('Delete');
    await key('z', { ctrlKey: true });
    await until(() => !world.trash.size && tile(11));
    await until(() => button('Do it again'));
    await click(button('Do it again'));
    await until(() => world.trash.has(11) && !tile(11));
    expect(calls('delete_forever')).toEqual([]);
    await key('z', { ctrlKey: true });
    await until(() => !world.trash.size);
  });

  it('copies that take no space: says they can’t be done again, and makes none', async () => {
    await openLibrary(A);
    // (Beta is the folder used most then.)
    await drag(tile(12), $('.side-row[data-order="2"]'));
    tile(11).dispatchEvent(event('contextmenu', { clientX: 5, clientY: 5 }));
    await until(() => button('Free copy to…'));
    $$('.menu.context > .menu-item').find((b) => b.textContent.includes('Free copy to…')).dispatchEvent(event('pointerover'));
    await until(() => $$('.menu.sub .menu-item').length);
    await click($$('.menu.sub .menu-item').find((b) => b.textContent.startsWith('Beta')));
    await until(() => undo.peekUndo()?.label.startsWith('Made 1'));
    const n = world.items.length;
    await key('z', { ctrlKey: true });
    await until(() => world.items.length === n - 1);
    await key('y', { ctrlKey: true });
    await until(() => toast().includes('can’t be done again'));
    expect(calls('free_copy')).toHaveLength(1);
  });
});

describe('dragging', () => {
  it('a small drag let go over the page moves nothing', async () => {
    await openLibrary({ kind: 'favourites' });
    expect(await drag(tile(13))).toBeNull();
    expect(inFolder(13)).toBe(1);
    expect(calls('move_items')).toEqual([]);
    expect(undo.peekUndo()).toBeNull();
  });

  it('several pictures: not onto the folder they are all in, but onto another one', async () => {
    await openLibrary(A);
    await click(tile(11));
    await click(tile(12), { ctrlKey: true });
    await drag(tile(12), $('.side-row[data-order="1"]'));
    expect(calls('move_items')).toEqual([]);
    expect(selected().sort()).toEqual([11, 12]);
    await drag(tile(12), $('.side-row[data-order="2"]'));
    expect([inFolder(11), inFolder(12)]).toEqual([2, 2]);
    expect(tiles()).toEqual([13]);
  });

  it('a move asks for the folder list again, not for every picture', async () => {
    await openLibrary(A);
    world.log.length = 0;
    await drag(tile(11), $('.side-row[data-order="2"]'));
    await sleep(40);
    expect(calls('library_page').map(([, a]) => a.filter)).toEqual([null]);
    expect($('.side-row[data-order="2"] .count').textContent).toBe('3');
  });
});

describe('answers that arrive late', () => {
  it('something finishing in the folder you left does not fill the one you are in', async () => {
    await openLibrary(A);
    await click(tile(11));
    world.wait = { delete_items: 60, library_page: 40 };
    await key('Delete');
    await goTo(B);
    await sleep(200);
    expect([heading(), tiles().sort(), loading()]).toEqual(['Beta', [21, 22], false]);
  });

  it('background work finishing while a folder opens does not leave “loading…” on', async () => {
    await openLibrary(A);
    await sleep(1600); // (background changes wait until you have paused: calm.ts)
    world.wait.library_page = 500;
    goToSoon(B);
    await sleep(40);
    mockEmit('import-done', { job: 1, imported: 1, duplicates: 0, skippedCount: 0, failed: [], bytes: 1, seconds: 1, cancelled: false });
    await until(() => calls('library_page').length === 3, 'the background load starts while the folder opens');
    await sleep(700);
    expect([tiles().sort(), loading()]).toEqual([[21, 22], false]);
  });
});

describe('what is selected afterwards', () => {
  beforeEach(() => {
    world.items = ids(100, 20).map((id) => item(id, 1));
  });

  it('Delete selects the next picture, and the one before at the end', async () => {
    await openLibrary(A);
    const order = tiles();
    await click(tile(order[5]));
    await key('Delete');
    expect(selected()).toEqual([order[6]]);
    await key('Delete');
    expect(selected()).toEqual([order[7]]);
    await key('ArrowRight');
    expect(selected()).toEqual([order[8]]);
    await key('End');
    await key('Delete');
    await sleep(30);
    expect(selected()).toEqual([order[18]]);
    expect([...world.trash].sort()).toEqual([order[5], order[6], order[19]].sort());
  });

  it('a delete that fails brings the picture and the selection back', async () => {
    world.fails.delete_items = 'The vault is busy';
    await openLibrary(A);
    const order = tiles();
    await click(tile(order[5]));
    await key('Delete');
    await until(() => tiles().length === order.length && problems(), 'it is back');
    expect(tiles()).toEqual(order);
    expect(selected()).toEqual([order[5]]);
    expect(problems()).toContain('The vault is busy');
    expect(undo.peekUndo()).toBeNull();
  });

  it('F favourites the selection, and takes it out again', async () => {
    await openLibrary(A);
    const [one, two] = tiles();
    await click(tile(one));
    await click(tile(two), { ctrlKey: true });
    await key('f');
    await until(() => world.items.filter((i) => i.favourite).length === 2);
    await key('f', { repeat: true });
    await sleep(20);
    expect(calls('set_favourite')).toHaveLength(1);
    await key('f');
    await until(() => world.items.every((i) => !i.favourite));
  });

  it('on the Favourites page F goes on to the next one', async () => {
    world.items.forEach((i) => { i.favourite = i.id < 104; });
    await openLibrary({ kind: 'favourites' });
    const order = tiles();
    await click(tile(order[1]));
    await key('f');
    await until(() => tiles().length === 3);
    expect(selected()).toEqual([order[2]]);
  });
});

describe('under another screen', () => {
  it('selection, cut things, undo and scroll position are still there, and changes show', async () => {
    world.items = ids(100, 200).map((id) => item(id, 1));
    await openLibrary(A);
    const order = tiles();
    await click(tile(order[0]));
    await key('Delete');
    await click(tile(order[3]));
    await key('x', { ctrlKey: true });
    main().scrollTop = 120;
    await sleep(10);
    await cover(true);
    world.trash.add(order[4]);
    await key('Delete'); // (a key pressed there isn't for the library)
    await cover(false);
    await until(() => !tiles().includes(order[4]), 'what changed meanwhile is loaded');
    expect(selected()).toEqual([order[3]]);
    expect(main().scrollTop).toBe(120);
    expect($$('.tile.cut').map((e) => Number(e.dataset.item))).toEqual([order[3]]);
    expect(undo.peekUndo()?.label).toBe('Moved 1 item to the trash');
    expect([...world.trash].sort()).toEqual([order[0], order[4]].sort());
  });

  it('an open window closes, so it does not hold the keyboard there', async () => {
    await openLibrary(A);
    await click(tile(11));
    await key('F2');
    await until(() => $('[role=dialog]'));
    await cover(true);
    await until(() => !$('[role=dialog]'), 'the window closes');
  });
});

describe('showing one item', () => {
  const showInFolder = async (id: number) => {
    tile(id).dispatchEvent(event('contextmenu', { clientX: 5, clientY: 5 }));
    await until(() => button('Show in its folder'));
    await click(button('Show in its folder'));
  };
  beforeEach(() => {
    world.items = [...ids(1000, 600).map((id) => item(id, 1)), item(5, 1, { favourite: true, takenAt: 1 })];
  });

  it('“Show in its folder” ends on the item, also when its folder was scrolled elsewhere before', async () => {
    await openLibrary(A);
    main().scrollTop = 700;
    await sleep(10);
    await goTo({ kind: 'favourites' });
    await sleep(160);
    await showInFolder(5);
    await until(() => selected()[0] === 5, 'the item is selected');
    await sleep(1000); // (the old position used to come back within a second)
    const r = tile(5).getBoundingClientRect();
    expect(viewNow()).toEqual(A);
    expect(r.top >= 0 && r.bottom <= 900).toBe(true);
  });

  it('a type filter that would hide it goes', async () => {
    await openLibrary(A);
    await click(button('View'));
    button('Show: all types').dispatchEvent(event('click'));
    await sleep(10);
    await click($$('.menu-item').find((b) => b.textContent.includes('Videos')));
    await until(() => !tiles().length);
    expect(main().textContent).toContain('601 other items are hidden');
    await goTo({ kind: 'favourites' });
    await showInFolder(5);
    await until(() => selected()[0] === 5, 'the item shows');
  });

  it('scrolling by a key right after a folder opened is not undone', async () => {
    await openLibrary(B);
    await goTo(A);
    await key('End');
    const at = main().scrollTop;
    expect(at).toBeGreaterThan(900);
    await sleep(1000);
    expect(main().scrollTop).toBe(at);
  });
});

describe('deleting a folder', () => {
  const ask = async () => {
    await openLibrary({ kind: 'folders' });
    await click($('.fcard[data-card="1"] .fcover'));
    await key('Delete');
  };
  const go = () => $$('[role=dialog] button').find((b) => b.textContent.includes('Move to trash'));

  it('asks at once, and waits for the favourites check before it can be confirmed', async () => {
    world.wait.folders_protected = 80;
    world.protected = { favourites: 1, copies: 0, originals: 0, total: 1 };
    await ask();
    expect(go()?.hasAttribute('disabled')).toBe(true);
    await click(go());
    await until(() => button('Keep them'), 'the question offers to keep the favourite');
    expect(calls('delete_folders')).toEqual([]);
  });

  it('says so when that could not be checked', async () => {
    world.fails.folders_protected = 'busy';
    await ask();
    await until(() => !go().hasAttribute('disabled'));
    expect($('[role=dialog]').textContent).toContain('Couldn’t check whether favourites');
  });

  it('an answer for a question that was closed opens nothing', async () => {
    world.wait.folders_protected = 60;
    world.protected = { favourites: 1, copies: 0, originals: 0, total: 1 };
    await ask();
    await click($$('[role=dialog] button').find((b) => b.textContent === 'Cancel'));
    await sleep(100);
    expect($('[role=dialog]')).toBeNull();
  });
});

describe('the order of a page', () => {
  it('Recently added: what was added last comes first, whenever it was taken', async () => {
    world.items = [item(1, 1, { importedAt: 900, takenAt: 5 }), item(2, 1, { importedAt: 100, takenAt: 800 })];
    await openLibrary({ kind: 'recent' });
    expect(tiles()).toEqual([1, 2]);
  });

  it('Continue watching: what you watched last comes first, in the viewer too', async () => {
    world.items = [item(1, 1, { takenAt: 5, resumeMs: 10, views: 9 }), item(2, 1, { takenAt: 800, resumeMs: 10, views: 1 })];
    await openLibrary({ kind: 'continue' });
    expect(tiles()).toEqual([1, 2]);
    tile(1).dispatchEvent(event('dblclick'));
    await sleep(20);
    expect(went[0]).toMatchObject({ name: 'viewer', order: 'listed' });
  });
});

it('folders with the same name: a menu shows only its own rows', async () => {
  world.folders = [folder(1, 'Alpha'), folder(2, 'Anna'), folder(3, 'Eva'), folder(4, 'Selfies', 2), folder(5, 'Selfies', 3)];
  await openLibrary(A);
  // Two moves make both “Selfies” the folders used most.
  for (const f of [4, 5]) await drag(tile(f === 4 ? 11 : 12), $(`.side-row[data-order="${f}"]`));
  tile(13).dispatchEvent(event('contextmenu', { clientX: 5, clientY: 5 }));
  await until(() => button('Move to…'));
  const sub = async (label: string) => {
    $$('.menu.context > .menu-item').find((b) => b.textContent.includes(label)).dispatchEvent(event('pointerover'));
    await sleep(20);
    return $$('.menu.sub .menu-item').map((b) => b.textContent as string);
  };
  const play = await sub('More ways to play');
  expect((await sub('Move to…')).filter((t) => t.startsWith('Selfies'))).toHaveLength(2);
  expect(await sub('More ways to play')).toEqual(play);
});

describe('quick sort', () => {
  const open = async () => {
    await openLibrary(A);
    $('.side-row[data-order="1"]').dispatchEvent(event('contextmenu', { clientX: 5, clientY: 5 }));
    await until(() => button('Quick sort'));
    await click(button('Quick sort'));
    await until(() => $('.qsort-name'));
  };
  const type = async (text: string) => {
    const box = $('.qsort-search input');
    box.value = text;
    box.dispatchEvent(event('input'));
    await sleep(20);
  };
  const enter = (o = {}) => $('.qsort-search input').dispatchEvent(event('keydown', { key: 'Enter', ...o }));

  it('Enter pressed twice, or held, sends one picture', async () => {
    world.wait.move_items = 40;
    await open();
    await type('beta');
    enter();
    enter();
    enter({ repeat: true });
    await sleep(150);
    expect(calls('move_items')).toHaveLength(1);
    expect($('.qsort-name').textContent).toBe('item 12.jpg');
  });

  it('a folder made there can be used for the next one', async () => {
    await open();
    await type('Summer');
    enter();
    await until(() => $('.qsort-name').textContent === 'item 12.jpg');
    await type('summ');
    expect($('.qsort-results .menu-item').textContent).toContain('Summer');
  });

  it('a failure is said, and the picture stays', async () => {
    world.fails.delete_items = 'The vault is busy';
    await open();
    $('.qsort-search input').dispatchEvent(event('keydown', { key: 'Delete' }));
    await until(() => $('.qsort-note')?.textContent.includes('busy'));
    expect($('.qsort-name').textContent).toBe('item 11.jpg');
  });
});

it('the page is a target for files from outside', async () => {
  const { dropTarget } = await import('../drop');
  await openLibrary(B);
  expect(dropTarget(main())).toBe('folder:2');
  expect(page.doc.querySelectorAll('main[data-drop]')).toEqual([]);
});
