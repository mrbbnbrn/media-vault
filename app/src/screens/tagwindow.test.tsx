// The tag window (components/TagWindow.tsx) in the real library over a made-up vault.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { $, $$, calls, click, closeLibrary, folder, item, key, openLibrary, tile, undo, until, world } from '../testing/libraryworld';
import { event } from '../testing/fakepage';
import { installKeyGuard } from '../keylayers';

vi.setConfig({ testTimeout: 40_000 });
installKeyGuard(); // (as main.tsx does: dialogs get their keys first)

const A = { kind: 'folder', id: 1 } as const;
beforeEach(() => {
  world.folders = [folder(1, 'Alpha'), folder(2, 'Beta')];
  world.items = [item(11, 1), item(12, 1), item(13, 1)];
  world.tags = {
    sun: { color: null, items: [11, 12], folders: [] },
    sea: { color: '#123456', items: [11], folders: [] },
    snow: { color: null, items: [99, 98], folders: [2] },
  };
});
afterEach(closeLibrary);

const box = () => $('[role=dialog] input[type=search]');
const chips = () => $$('.tagwin-has .chip').map((e) => e.textContent.trim());
const offered = () => $$('.tagwin-more .chip').map((e) => e.textContent.trim());
/** The button that says this (in what they have, or in what is offered). */
const by = (text: string) => $$('[role=dialog] button').find((b) => b.textContent.includes(text));
const type = async (text: string) => {
  box().value = text;
  box().dispatchEvent(event('input'));
  await until(() => offered().length);
};
const enter = () => box().dispatchEvent(event('keydown', { key: 'Enter' }));
const openBoth = async () => {
  await openLibrary(A);
  await click(tile(11));
  await click(tile(12), { ctrlKey: true });
  await key('t');
  await until(() => chips().length, 'the tags show');
};

describe('the tag window', () => {
  it('T shows the tags of what is selected: on all of them, or on how many', async () => {
    await openBoth();
    expect($('[role=dialog] h2').textContent).toBe('Tags of 2 items');
    expect(chips()).toEqual(['sun', 'sea 1 of 2']);
    expect(offered()).toEqual(['snow']);
  });

  it('a click puts one on the rest, or takes it off all; Ctrl+Z there brings it back with its colour', async () => {
    await openBoth();
    await click(by('sea'));
    await until(() => world.tags.sea.items.length === 2 && chips().includes('sea'));
    expect(undo.peekUndo()?.label).toBe('Tagged 1 item “sea”');
    await click(by('sea')); // (on both now: off again, and nothing else has it)
    await until(() => !world.tags.sea && !chips().includes('sea'));
    await key('z', { ctrlKey: true });
    await until(() => chips().includes('sea'));
    expect(world.tags.sea).toEqual({ color: '#123456', items: [11, 12], folders: [] });
    await key('z', { ctrlKey: true });
    await until(() => chips().includes('sea 1 of 2'));
    expect(world.tags.sea.items).toEqual([11]);
  });

  it('Enter takes the marked one, else makes the new one; with nothing typed it closes', async () => {
    await openBoth();
    await type('sn');
    expect(offered()).toEqual(['snowEnter', 'New tag “sn”']);
    enter();
    await until(() => chips().includes('snow'));
    expect(world.tags.snow.items).toEqual([99, 98, 11, 12]);
    await type('trip, night');
    enter();
    await until(() => chips().includes('night') && chips().includes('trip'));
    expect(calls('tag_items').at(-1)![1]).toEqual({ ids: [11, 12], tags: ['trip', 'night'] });
    enter();
    await until(() => !box());
  });

  it('Ctrl+Z in it never undoes what was done before it opened', async () => {
    await openLibrary(A);
    undo.pushUndo('Something earlier', async () => { throw new Error('undone'); });
    undo.peekUndo()!.at -= 1000;
    await click(tile(11));
    await key('t');
    await until(() => chips().length);
    await key('z', { ctrlKey: true });
    expect(undo.peekUndo()?.label).toBe('Something earlier');
  });

  it('T with nothing selected opens nothing', async () => {
    await openLibrary(A);
    await key('t');
    expect(box()).toBeNull();
  });
});
