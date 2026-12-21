// Finding things in the library window, with the real screen over a made-up
// vault (testing/libraryworld.tsx): the Filter button, Recently viewed,
// searching inside a folder, and folders left out of the river.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  $, $$, button, calls, click, closeLibrary, folder, goTo, heading, item, key, openLibrary, selected, sleep, tile, tiles, undo, until, viewNow, went, world,
} from '../testing/libraryworld';
import { event } from '../testing/fakepage';

const { openVaultRiver, riverOpen } = await import('../components/river/launch');

vi.setConfig({ testTimeout: 40_000 });

const A = { kind: 'folder', id: 1 } as const;
const menu = async (el: { dispatchEvent: (e: unknown) => void }) => {
  el.dispatchEvent(event('contextmenu', { clientX: 5, clientY: 5 }));
  await until(() => $('.menu.context'));
};
const row = (text: string) => $$('.menu.context > .menu-item').find((b) => b.textContent.includes(text));
const choose = async (label: string) => {
  if (!$('.filter-panel')) await click(button('Filter'));
  await click($$('.filter-pick').find((b) => b.textContent === label));
};
const labelled = (label: string) => $$('button').find((b) => b.getAttribute('aria-label') === label);
const chips = () => $$('.filter-chips .chip').map((c) => c.textContent);
const head = () => $('.lib-head').textContent as string;

beforeEach(() => {
  world.folders = [folder(1, 'Alpha'), folder(2, 'Beta', 1), folder(3, 'Gamma')];
  world.items = [
    item(11, 1, { kind: 'video', durationMs: 5000 }), item(12, 1, { views: 3 }), item(13, 1, { favourite: true }), item(14, 1, { kind: 'video', durationMs: 90_000, favourite: true }),
    item(21, 2), item(31, 3),
  ];
});
afterEach(closeLibrary);

describe('the Filter button', () => {
  it('asks the library for the rows that fit, says how many of how many, and a chip takes it off', async () => {
    await openLibrary(A);
    await choose('Videos');
    await until(() => tiles().length === 2);
    expect(calls('library_page').at(-1)![1].filter).toEqual({ folder: 1, narrow: { kinds: ['video'] } });
    expect(head()).toContain('2 of 4 items');
    await choose('Not favourites');
    await until(() => tiles().length === 1);
    expect([tiles(), chips()]).toEqual([[11], ['Videos', 'Not favourites']]);
    await click(labelled('Take off: Videos'));
    await until(() => tiles().length === 2);
    expect(tiles().sort()).toEqual([11, 12]);
    // It is part of the page: another page doesn't have it, and here it is gone with the last chip.
    await click(labelled('Take off: Not favourites'));
    await until(() => tiles().length === 4);
    expect([viewNow(), $('.filter-chips')]).toEqual([A, null]);
  });

  it('plays, selects and sends to the river only what shows', async () => {
    await openLibrary({ kind: 'all' });
    await choose('Videos');
    await until(() => tiles().length === 2);
    await key('Escape');
    expect($('.filter-panel')).toBeNull();
    await key('a', { ctrlKey: true });
    expect(selected().sort()).toEqual([11, 14]);
    await click(button('Slideshow'));
    expect(went[0].items.map((i: { itemId: number }) => i.itemId).sort()).toEqual([11, 14]);
  });

  it('what it hides is not selected any more, so Delete never takes what you cannot see', async () => {
    await openLibrary(A);
    await key('a', { ctrlKey: true });
    expect(selected()).toHaveLength(4);
    await choose('Videos');
    await until(() => tiles().length === 2);
    await key('Escape');
    await key('Delete');
    await sleep(30);
    expect(calls('delete_items')).toEqual([]);
  });

  it('what no longer fits leaves the page, and the next one is selected', async () => {
    await openLibrary(A);
    await choose('Not favourites');
    await until(() => tiles().length === 2);
    await key('Escape');
    const [first, second] = tiles();
    await click(tile(first));
    await key('f');
    await until(() => tiles().length === 1);
    expect([tiles(), selected()]).toEqual([[second], [second]]);
    await key('Delete');
    await sleep(30);
    expect([...world.trash]).toEqual([second]);
    expect(head()).toContain('0 of 3 items');
  });

  it('an empty page says why, and one click shows everything', async () => {
    await openLibrary({ kind: 'favourites' });
    await choose('PDFs');
    await until(() => !tiles().length);
    expect($('main').textContent).toContain('No PDFs here');
    expect($('main').textContent).toContain('2 other items are hidden');
    await click(button('Show everything'));
    await until(() => tiles().length === 2);
  });

  it('the pages with their own order keep it', async () => {
    world.items = [item(1, 1, { resumeMs: 5, views: 1, favourite: true }), item(2, 1, { resumeMs: 5, views: 9, favourite: true }), item(3, 1, { resumeMs: 5, views: 5 })];
    await openLibrary({ kind: 'continue' });
    expect(tiles()).toEqual([2, 3, 1]);
    await choose('Favourites');
    await until(() => tiles().length === 2);
    expect([tiles(), head().includes('2 of 3 items')]).toEqual([[2, 1], true]);
  });

  it('works on what an import just brought, too', async () => {
    const { keepArrived } = await import('../arrived');
    await openLibrary({ kind: 'arrived', lot: keepArrived([11, 12, 31]) });
    expect(tiles().length).toBe(3);
    await choose('Videos');
    await until(() => tiles().length === 1);
    expect([tiles(), head().includes('1 of 3 items')]).toEqual([[11], true]);
  });

  it('tags given with “No tags” on: it leaves the page, the tag window stays on it', async () => {
    await openLibrary(A);
    await choose('No tags');
    await key('Escape');
    const [first, second] = tiles();
    await click(tile(first));
    await key('t');
    await until(() => $('[role=dialog] input'));
    const add = async (text: string) => {
      const box = $('[role=dialog] input');
      box.value = text;
      box.dispatchEvent(event('input'));
      await sleep(20);
      box.dispatchEvent(event('keydown', { key: 'Enter' }));
      await until(() => world.tags[text]);
    };
    await add('sea');
    await until(() => !tiles().includes(first));
    await add('sun');
    expect([world.tags.sea.items, world.tags.sun.items, selected()]).toEqual([[first], [first], [second]]);
    expect($('[role=dialog]').textContent).toContain(`item ${first}.jpg`);
  });

  it('Statistics: what was never opened, and one type', async () => {
    await openLibrary({ kind: 'stats' });
    await until(() => button('Never opened'));
    await click(button('Never opened'));
    await until(() => tiles().length);
    expect([heading(), chips(), tiles().includes(12)]).toEqual(['All media', ['Never opened'], false]);
  });
});

describe('Recently viewed', () => {
  const now = Math.floor(Date.now() / 1000);
  beforeEach(() => {
    world.items = [item(1, 1, { lastViewedAt: now - 5 }), item(2, 1, { lastViewedAt: now - 9 * 86_400 }), item(3, 1), item(4, 2, { lastViewedAt: now - 60 })];
  });

  it('last one first, by day, and opens in that order', async () => {
    await openLibrary({ kind: 'viewed' });
    expect(tiles()).toEqual([1, 4, 2]);
    expect($$('.group-head, .month-head, [data-group]').length || $('main').textContent.includes('Today')).toBeTruthy();
    expect($('main').textContent).toContain('at least 2 seconds');
    tile(4).dispatchEvent(event('dblclick'));
    await sleep(20);
    expect(went[0]).toMatchObject({ name: 'viewer', order: 'listed', startKey: 'v4' });
  });

  it('is cleared after asking, and Ctrl+Z brings it back', async () => {
    await openLibrary({ kind: 'viewed' });
    await click(button('Clear this list…'));
    await until(() => $('[role=dialog]'));
    expect(calls('viewed_forget')).toEqual([]);
    await click($$('[role=dialog] button').find((b) => b.textContent === 'Clear the list'));
    await until(() => !tiles().length);
    expect(calls('viewed_forget')[0][1]).toEqual({ ids: null, everything: false });
    expect(button('Clear this list…')).toBeUndefined();
    await until(() => !$('[role=dialog]'));
    await key('z', { ctrlKey: true });
    await until(() => tiles().length === 3);
    expect(tiles()).toEqual([1, 4, 2]);
    // Cleared again with Ctrl+Y, and that can be undone too.
    await key('y', { ctrlKey: true });
    await until(() => !tiles().length);
    await key('z', { ctrlKey: true });
    await until(() => tiles().length === 3);
    expect(tiles()).toEqual([1, 4, 2]);
  });

  it('one can be taken off the list', async () => {
    await openLibrary({ kind: 'viewed' });
    await menu(tile(4));
    await click(row('Take off this list'));
    await until(() => tiles().length === 2);
    expect([calls('viewed_forget')[0][1].ids, selected(), world.trash.size]).toEqual([[4], [2], 0]);
  });
});

describe('searching inside a folder', () => {
  const type = async (text: string) => {
    const box = $('#lib-search');
    box.value = text;
    box.dispatchEvent(event('input'));
    await sleep(20);
  };
  const enter = async () => {
    $('#lib-search').dispatchEvent(event('keydown', { key: 'Enter' }));
    await sleep(40);
  };

  it('Ctrl+F in a folder stays in it and its subfolders; × searches everywhere', async () => {
    await openLibrary(A);
    await key('f', { ctrlKey: true });
    await until(() => $('.search .chip.within'));
    expect($('.search .chip.within').textContent).toBe(' in “Alpha”');
    await type('item');
    $('#lib-search').dispatchEvent(event('keydown', { key: 'ArrowUp' }));
    await enter();
    await until(() => viewNow().kind === 'search');
    expect(viewNow()).toEqual({ kind: 'search', tags: [], names: ['item'], people: [], within: 1 });
    await until(() => tiles().length === 5);
    expect(tiles()).toContain(21);
    expect(tiles()).not.toContain(31);
    expect(heading()).toContain('in “Alpha”');
    await click(labelled('Search everywhere'));
    await until(() => tiles().length === 6);
    expect(viewNow()).toEqual({ kind: 'search', tags: [], names: ['item'], people: [] });
  });

  it('two words find names with both, in any order; in quotes only as they stand', async () => {
    world.items[0].name = '2019 at the beach.jpg';
    world.items[1].name = 'beach 2019.jpg';
    await openLibrary({ kind: 'all' });
    await type('beach 2019');
    await enter();
    await until(() => tiles().length === 2);
    expect(viewNow()).toEqual({ kind: 'search', tags: [], names: ['beach', '2019'], people: [] });
    await goTo({ kind: 'all' });
    await type('"beach 2019"');
    await enter();
    await until(() => tiles().length === 1);
    expect(viewNow()).toMatchObject({ names: ['beach 2019'] });
  });

  it('a click in the box still searches everywhere, and offers the folder', async () => {
    await openLibrary(A);
    $('#lib-search').focus();
    $('#lib-search').dispatchEvent(event('focusin'));
    await until(() => $('.search .chip.dashed'));
    await type('item');
    await enter();
    expect(viewNow()).toEqual({ kind: 'search', tags: [], names: ['item'], people: [] });
  });

  it('narrowing down keeps the filter; taking the last word away goes back to the folder', async () => {
    await goToFiltered();
    await key('f', { ctrlKey: true });
    await type('item');
    await enter();
    await until(() => viewNow().kind === 'search');
    expect(viewNow().filter).toEqual({ kinds: ['video'] });
    await click(labelled('Remove item'));
    await until(() => viewNow().kind === 'folder');
    expect(viewNow()).toEqual(A);
  });
  const goToFiltered = async () => {
    await openLibrary(A);
    await choose('Videos');
    await until(() => tiles().length === 2);
    await key('Escape');
  };

  it('nothing found there: one button searches everywhere', async () => {
    await openLibrary({ kind: 'search', tags: [], names: ['31'], people: [], within: 1 });
    await until(() => button('Search everywhere'));
    await click(button('Search everywhere'));
    await until(() => tiles().length === 1);
    expect(tiles()).toEqual([31]);
  });
});

describe('sorting', () => {
  it('offers only what means something here, and the viewer plays it in that order', async () => {
    await openLibrary({ kind: 'all' });
    const sorts = async () => {
      await click(button('View ▾'));
      button('Sort: ').dispatchEvent(event('click'));
      await sleep(10);
      return $$('.menu .menu-item').map((b) => b.textContent as string);
    };
    expect((await sorts()).some((t) => t.includes('weight'))).toBe(false);
    await click($$('.menu-item').find((b) => b.textContent.includes('Longest first')));
    await until(() => tiles()[0] === 14);
    expect(tiles().slice(0, 2)).toEqual([14, 11]);
    tile(11).dispatchEvent(event('dblclick'));
    await sleep(20);
    expect(went[0]).toMatchObject({ order: 'listed' });
    expect(went[0].items.slice(0, 2).map((i: { itemId: number }) => i.itemId)).toEqual([14, 11]);
  });
});

describe('left out of the river, picks and memories', () => {
  it('is switched in the folder’s menu, shows on the card, and its subfolders say where it was set', async () => {
    await openLibrary({ kind: 'folders' });
    await menu($('.fcard[data-card="1"]'));
    await click(row('Leave out of the river'));
    await until(() => $('.fcard[data-card="1"] .left-out'));
    expect([...world.leftOut]).toEqual([1]);
    expect(!!$('.fcard[data-card="2"] .left-out')).toBe(true);
    expect($('.fcard[data-card="3"] .left-out')).toBeNull();
    await menu($('.fcard[data-card="2"]'));
    expect([row('Leave out of the river').textContent.includes('set on “Alpha”'), row('Leave out of the river').disabled]).toEqual([true, true]);
    await key('Escape');
    expect(undo.peekUndo()?.label).toContain('Left “Alpha” out');
    await key('z', { ctrlKey: true });
    await until(() => !$('.left-out'));
    expect(world.leftOut.size).toBe(0);
    await key('y', { ctrlKey: true });
    await until(() => $('.fcard[data-card="1"] .left-out'));
    expect([...world.leftOut]).toEqual([1]);
  });

  it('several at once: undoing it leaves the one that was out already', async () => {
    world.leftOut.add(3);
    await openLibrary({ kind: 'folders' });
    await click($('.fcard[data-card="1"] .fcover'));
    await click($('.fcard[data-card="3"] .fcover'), { ctrlKey: true });
    await menu($('.fcard[data-card="3"]'));
    await click(row('Leave out of the river'));
    await until(() => world.leftOut.has(1));
    await key('z', { ctrlKey: true });
    await until(() => !world.leftOut.has(1));
    expect([...world.leftOut]).toEqual([3]);
  });
});

it('the vault’s river and Memories have nothing from a folder that is left out', async () => {
  world.items = Array.from({ length: 12 }, (_, i) => item(i + 1, 2, { favourite: true }));
  const said: string[] = [];
  await openLibrary({ kind: 'memories' });
  await until(() => $('main').textContent.includes('Favourites of'));
  world.leftOut.add(1); // (Around folder 2, where they all are.)
  await openVaultRiver((t) => said.push(t));
  expect([riverOpen(), said.length]).toEqual([false, 1]);
  await goTo({ kind: 'folders' });
  await goTo({ kind: 'memories' });
  await until(() => $('main').textContent.includes('No memories yet'));
});

it('a filter belongs to its page', async () => {
  await openLibrary(A);
  await choose('Videos');
  await until(() => tiles().length === 2);
  await key('Escape');
  await goTo({ kind: 'folder', id: 3 });
  expect([tiles(), chips()]).toEqual([[31], []]);
});
