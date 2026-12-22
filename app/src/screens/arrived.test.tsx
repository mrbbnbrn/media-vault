// After an import, or when things came from the phone: "Show them", "Tag them", "Quick sort" (arrived.ts).

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { $, $$, button, calls, click, closeLibrary, cover, folder, goToSoon, heading, inFolder, item, mockEmit, openLibrary, tiles, until, viewNow, world } from '../testing/libraryworld';
import { event } from '../testing/fakepage';
import { setFolderOpener, setViewOpener } from '../folderlink';
import { listenForTransfer } from '../transfer';
import { rememberPlace } from '../viewmemory';
import { cleanView } from '../tabs/tabs';

vi.setConfig({ testTimeout: 40_000 });

beforeEach(() => {
  world.folders = [folder(1, 'Alpha'), folder(2, 'Beta'), folder(3, 'Gamma')];
  world.items = [item(11, 1), item(12, 1), item(13, 1), item(21, 2)];
  setViewOpener((v) => { if (v) goToSoon(v); });
});
afterEach(closeLibrary);

const done = { job: 1, imported: 2, duplicates: 0, skipped: [], skippedCount: 0, failed: [], cancelled: false, bytes: 2000, seconds: 1 };
const imported = (more = {}) => mockEmit('import-done', { ...done, ids: [12, 21], folders: 2, folder: null, ...more });
const card = () => $('.icard');

describe('after an import', () => {
  it('“Show them” is a page with exactly the new ones; one that is deleted leaves it', async () => {
    await openLibrary({ kind: 'folders' });
    imported();
    await until(card);
    expect(card().textContent).toContain('2 imported into 2 folders');
    await click(button('Show them'));
    await until(() => tiles().length === 2);
    expect([heading(), [...tiles()].sort()]).toEqual(['Just added', [12, 21]]);
    expect(card()).toBeNull();
    world.trash.add(12);
    goToSoon({ kind: 'folders' });
    await until(() => heading() === 'All folders');
    imported({ job: 2, ids: [12] });
    await until(card);
    await click(button('Show it'));
    await until(() => heading() === 'Just added' && !tiles().length);
  });

  it('says where they went, and tags all of them', async () => {
    await openLibrary({ kind: 'folders' });
    imported({ ids: [11, 12], folders: 1, folder: 1 });
    await until(card);
    expect(card().textContent).toContain('2 imported into “Alpha”');
    await click(button('Tag them…'));
    await until(() => $('[role=dialog] h2'));
    expect($('[role=dialog] h2').textContent).toBe('Tags of 2 items');
    expect(calls('tags_of_items')[0][1]).toEqual({ ids: [11, 12] });
  });

  it('says so when they are not in a folder', async () => {
    await openLibrary({ kind: 'all' });
    imported({ folders: 1, folder: null });
    await until(card);
    expect(card().textContent).toContain('2 imported into “Not in a folder”');
    expect(button('Quick sort…')).toBeTruthy();
  });

  it('“Tag them” in the settings goes to the library first: its window is there', async () => {
    const opened: unknown[] = [];
    setViewOpener((v) => {
      opened.push(v);
      void cover(false);
    });
    await openLibrary({ kind: 'folders' });
    await cover(true);
    listenForTransfer();
    mockEmit('transfer-done', { dir: 'receive', done: 2, have: 0, cant: 0, failed: [], cancelled: false, stopped: null, waiting: 0, locked: false, folder: 3, ids: [11, 12] } as any);
    await until(() => button('Tag them…'));
    await click(button('Tag them…'));
    await until(() => $('[role=dialog] h2'));
    expect([opened, $('[role=dialog] h2').textContent, !!$('.library.covered')]).toEqual([[null], 'Tags of 2 items', false]);
  });

  it('quick sort goes through the new ones only', async () => {
    await openLibrary({ kind: 'folders' });
    imported();
    await until(card);
    await click(button('Quick sort…'));
    await until(() => $('.qsort-name'));
    expect($('.qsort-head').textContent).toContain('1 of 2');
    const box = $('.qsort-search input');
    box.value = 'gam';
    box.dispatchEvent(event('input'));
    await until(() => $$('.qsort-results .menu-item').length);
    box.dispatchEvent(event('keydown', { key: 'Enter' }));
    await until(() => inFolder(12) === 3);
    expect([inFolder(11), inFolder(21)]).toEqual([1, 2]);
    expect(calls('query_items').filter(([, a]) => a.filter.folder !== undefined)).toEqual([]);
  });

  it('nothing new: nothing offered', async () => {
    await openLibrary({ kind: 'folders' });
    imported({ imported: 0, ids: [], folders: 0, duplicates: 3 });
    await until(card);
    expect(button('Show')).toBeUndefined();
    expect(button('Quick sort')).toBeUndefined();
  });

  it('that page is not kept for the next time (what was new then isn’t known any more)', async () => {
    vi.useFakeTimers();
    try {
      rememberPlace({ view: { kind: 'arrived', lot: 1 } });
      vi.advanceTimersByTime(5000);
    } finally {
      vi.useRealTimers();
    }
    expect(calls('ui_set').filter(([, a]) => a.key === 'last')).toEqual([]);
    expect(cleanView({ kind: 'arrived', lot: 1 })).toBeNull();
  });
});

describe('made by the app', () => {
  it('converting: “Show” opens the folder of the new one, or a page with all of them', async () => {
    const opened: unknown[] = [];
    setFolderOpener((id, one) => opened.push([id, one]));
    await openLibrary({ kind: 'folders' });
    const show = () => $$('.msg button').find((b) => b.textContent === 'Show');
    const converted = { error: null, cancelled: false, failed: [], replaced: 0 };
    mockEmit('convert-done', { ...converted, converted: 1, created: [21] });
    await until(show);
    await click(show());
    await until(() => opened.length);
    expect(opened).toEqual([[2, 21]]);
    mockEmit('convert-done', { ...converted, converted: 2, created: [12, 21] });
    await until(show);
    await click(show());
    await until(() => heading() === 'Just added' && tiles().length === 2);
    mockEmit('convert-done', { ...converted, converted: 0, created: [] });
    await until(() => $$('.msg-text').some((e) => e.textContent.includes('nothing was converted')));
    expect(show()).toBeUndefined();
  });
});

describe('from the phone', () => {
  it('the message offers the same for what arrived', async () => {
    await openLibrary({ kind: 'folders' });
    listenForTransfer();
    mockEmit('transfer-done', { dir: 'receive', done: 2, have: 0, cant: 0, failed: [], cancelled: false, stopped: null, waiting: 0, locked: false, folder: 2, ids: [12, 21] });
    await until(() => button('Tag them…'));
    expect(button('Open folder')).toBeTruthy();
    await click(button('Quick sort…'));
    await until(() => $('.qsort-name'));
    expect($('.qsort-head').textContent).toContain('1 of 2');
    expect(viewNow()).toEqual({ kind: 'folders' });
  });
});
