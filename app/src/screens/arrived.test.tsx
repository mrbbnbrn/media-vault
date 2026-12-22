// After an import, or when things came from the phone: "Show them", "Tag them", "Quick sort" (arrived.ts).

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { $, $$, button, calls, click, closeLibrary, cover, folder, goTo, goToSoon, heading, inFolder, item, key, mockEmit, openLibrary, problems, tile, tiles, until, viewNow, world } from '../testing/libraryworld';
import { event } from '../testing/fakepage';
import { setFolderOpener, setViewOpener } from '../folderlink';
import { listenForTransfer } from '../transfer';
import { goOnImport } from '../arrived';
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

describe('files that were in other folders before', () => {
  const twice = { elsewhere: [[12, 21]], elsewhereBytes: 4_100_000 };
  it('can be kept as copies that take no space: the one that was there first stays the original', async () => {
    await openLibrary({ kind: 'folder', id: 1 });
    imported(twice);
    await until(card);
    expect(card().textContent).toContain('1 of these is already in other folders');
    await click(button('Keep them as copies'));
    await until(() => card().textContent.includes('freed'));
    expect(calls('store_items_once')[0][1]).toEqual({ groups: [[21, 12]] });
    expect(button('Remove the new ones')).toBeUndefined();
  });

  it('or the new ones go to the trash, with Ctrl+Z', async () => {
    await openLibrary({ kind: 'folder', id: 1 });
    imported(twice);
    await until(card);
    await click(button('Remove the new ones'));
    await until(() => card().textContent.includes('in the trash'));
    expect([...world.trash]).toEqual([12]);
    await key('z', { ctrlKey: true });
    await until(() => !world.trash.size);
  });

  it('a zip that stayed packed says why; nothing elsewhere, nothing asked', async () => {
    await openLibrary({ kind: 'folder', id: 1 });
    imported({ notes: [['a.zip', 'added as it is, not unpacked: it has a password']] });
    await until(card);
    expect(card().textContent).toContain('“a.zip” was added as it is, not unpacked: it has a password.');
    expect(button('Remove the new ones')).toBeUndefined();
  });
});

describe('a deleted folder', () => {
  it('opens: one picture can come back; when nothing is left it is the trash again', async () => {
    world.trashFolders = [{ id: 2, name: 'Beta', location: 'Top level', deletedAt: 9, items: 2, bytes: 5, cover: null }];
    world.items = [item(11, 1), item(21, 2), item(22, 2)];
    world.trash.add(21).add(22);
    await openLibrary({ kind: 'trash' });
    await until(() => $('.fcard.trashed .fcover'));
    expect(tiles()).toEqual([]);
    await click($('.fcard.trashed .fcover'));
    await until(() => tiles().length === 2);
    expect(heading()).toBe('“Beta” in the trash');
    expect(button('Empty trash')).toBeUndefined();
    // (The folder's own button says "Restore the folder".)
    const restore = () => $$('button').find((b) => b.textContent.trim() === 'Restore');
    await click(tile(21));
    await click(restore());
    await until(() => tiles().length === 1);
    expect(calls('restore_items')[0][1]).toEqual({ ids: [21] });
    await click(tile(22));
    await click(restore());
    await until(() => heading() === 'Trash');
    expect(viewNow()).toEqual({ kind: 'trash' });
  });
});

describe('taking an import back', () => {
  const twelve = [12, 21];
  it('Ctrl+Z after an import undoes the import, Ctrl+Y brings it back', async () => {
    await openLibrary({ kind: 'folder', id: 1 });
    imported({ newFolders: [2] });
    await until(card);
    await key('z', { ctrlKey: true });
    await until(() => !tiles().includes(12));
    expect(calls('import_undo')[0][1]).toEqual({ ids: twelve, folders: [2] });
    expect([...world.trash].sort()).toEqual(twelve);
    await key('y', { ctrlKey: true });
    await until(() => tiles().includes(12));
    expect(calls('restore_folder').length + calls('restore_folders').length).toBeGreaterThan(0);
    expect(world.trash.size).toBe(0);
  });

  it('“Move them to…” on the card moves all of them', async () => {
    await openLibrary({ kind: 'folder', id: 1 });
    imported();
    await until(card);
    await click(button('Move them to…'));
    await until(() => $('[role=dialog] h2'));
    expect($('[role=dialog] h2').textContent).toBe('Move 2 items to…');
  });

  it('an import that brought nothing leaves Ctrl+Z as it was', async () => {
    await openLibrary({ kind: 'folder', id: 1 });
    imported({ imported: 0, ids: [], newFolders: [] });
    await until(card);
    await key('z', { ctrlKey: true });
    expect(calls('import_undo')).toEqual([]);
  });
});

describe('an import that a lock cut short', () => {
  const left = { id: 5, paths: ['D:\\a'], target: 2, archiveFolder: true, keepArchives: false, password: false, since: 1, done: 3, total: 9 };
  it('goes on where it was, with the same choices', async () => {
    await openLibrary({ kind: 'folders' });
    goOnImport([left, { ...left, id: 6, keepArchives: true }]);
    await until(() => calls('start_import').length === 2);
    expect(calls('start_import').map(([, a]) => a)).toEqual([
      { paths: ['D:\\a'], target: 2, passwords: null, archiveFolder: true, keepArchives: false, rest: 5 },
      { paths: ['D:\\a'], target: 2, passwords: null, archiveFolder: true, keepArchives: true, rest: 6 },
    ]);
  });

  it('several with a password: asked for one after the other', async () => {
    world.dropped = { files: 0, folders: 0, unsupported: 0, archives: [{ path: 'D:\\a', name: 'a.7z', parts: 1, needsPassword: true, media: 1, error: null }] };
    await openLibrary({ kind: 'folders' });
    goOnImport([left, { ...left, id: 6 }, { ...left, id: 7 }]);
    const box = () => $('#arch-pw');
    const answer = async (pw: string, imports: number) => {
      await until(() => box()?.value === '');
      box().value = pw;
      box().dispatchEvent(event('input'));
      await until(() => $('[role=dialog] .btn-primary')?.disabled === false);
      $('[role=dialog] form').dispatchEvent(event('submit'));
      await until(() => calls('start_import').length === imports);
    };
    await answer('one', 1);
    await until(() => box()?.value === '');
    await click($$('[role=dialog] button').find((b) => b.textContent === 'Cancel')); // (the second: not now)
    await answer('three', 2);
    await until(() => !box());
    expect(calls('start_import').map(([, a]) => [a.rest, a.passwords])).toEqual([[5, { 'D:\\a': 'one' }], [7, { 'D:\\a': 'three' }]]);
  });

  it('zips with a password: one tried on all, asked again for the others, and the rest added as they are', async () => {
    const zip = (path: string) => ({ path, name: `${path}.zip`, parts: 1, needsPassword: true, zip: true, media: 1, error: null });
    world.dropped = { files: 0, folders: 0, unsupported: 0, archives: [zip('A'), zip('B'), zip('C')] };
    world.passwords = { A: 'one', B: 'two', C: 'three' };
    await openLibrary({ kind: 'folders' });
    goOnImport([{ ...left, password: true }]);
    const type = async (pw: string) => {
      await until(() => $('#arch-pw')?.value === '');
      $('#arch-pw').value = pw;
      $('#arch-pw').dispatchEvent(event('input'));
      await until(() => $('[role=dialog] .btn-primary')?.disabled === false);
      $('[role=dialog] form').dispatchEvent(event('submit'));
    };
    await type('one');
    await until(() => $('[role=dialog] .error'));
    expect($('[role=dialog] .error').textContent).toContain('doesn’t open 2 of them');
    await type('two');
    await until(() => $('[role=dialog] .error')?.textContent.includes('“C.zip”'));
    // Wrong again: it says so, and what was typed stays to be put right.
    $('#arch-pw').value = 'no';
    $('#arch-pw').dispatchEvent(event('input'));
    await until(() => $('[role=dialog] .btn-primary')?.disabled === false);
    $('[role=dialog] form').dispatchEvent(event('submit'));
    await until(() => $('[role=dialog] .error')?.textContent.includes("doesn't open this archive"));
    expect(calls('start_import')).toEqual([]);
    await click(button('Add the .zip as it is'));
    await until(() => calls('start_import').length && !$('#arch-pw'));
    expect(calls('start_import')[0][1].passwords).toEqual({ A: 'one', B: 'two' });
  });

  it('a zip that was to go in as it is isn’t asked about again', async () => {
    world.dropped = { files: 0, folders: 0, unsupported: 0, archives: [{ path: 'A', name: 'a.zip', parts: 1, needsPassword: true, zip: true, media: 1, error: null }] };
    await openLibrary({ kind: 'folders' });
    goOnImport([left]);
    await until(() => calls('start_import').length);
    expect([calls('start_import')[0][1].passwords, $('#arch-pw')]).toEqual([null, null]);
  });

  it('asks for an archive’s password again, and says when the files are gone', async () => {
    world.dropped = { files: 0, folders: 0, unsupported: 0, archives: [{ path: 'D:\\a', name: 'a.7z', parts: 1, needsPassword: true, media: 1, error: null }] };
    await openLibrary({ kind: 'folders' });
    goOnImport([{ ...left, password: true }]);
    await until(() => $('#arch-pw'));
    expect(calls('start_import')).toEqual([]);
    world.dropped = { files: 0, folders: 0, archives: [], unsupported: 1 };
    goOnImport([left]);
    await until(() => problems());
    expect(problems()).toContain('aren’t there now');
    expect([calls('start_import'), calls('imports_forget')]).toEqual([[], []]);
  });
});

describe('pasting copies', () => {
  it('a big one offers copies that take no space: what was copied until then goes', async () => {
    world.items = [item(11, 1, { size: 3e9 }), item(12, 1), item(90, 2)];
    world.wait.copy_into = 2500;
    world.copied = { items: [90], folders: [], error: null, cancelled: true };
    await openLibrary({ kind: 'folder', id: 1 });
    await click(tile(11));
    await key('c', { ctrlKey: true });
    await goTo({ kind: 'folder', id: 3 });
    await key('v', { ctrlKey: true });
    const instead = () => button('take no space instead');
    await until(instead);
    await click(instead());
    await until(() => calls('free_copy').length);
    expect(calls('cancel_task').map(([, a]) => a)).toEqual([{ task: 'copy' }]);
    expect(calls('delete_forever')[0][1]).toEqual({ ids: [90] });
    expect(calls('free_copy')[0][1]).toEqual({ ids: [11], folder: 3 });
  });

  it('stopped with Stop: what is there stays, and Ctrl+Z takes it away', async () => {
    world.copied = { items: [21], folders: [], error: null, cancelled: true };
    await openLibrary({ kind: 'folder', id: 1 });
    await click(tile(11));
    await key('c', { ctrlKey: true });
    await goTo({ kind: 'folder', id: 2 });
    await key('v', { ctrlKey: true });
    await until(() => $('.undo-toast')?.textContent.includes('then stopped'));
    expect(button('take no space instead')).toBeUndefined();
    await key('z', { ctrlKey: true });
    await until(() => world.trash.has(21));
  });
});

describe('made by the app', () => {
  it('converting: Ctrl+Z puts the originals back, Ctrl+Y the new ones', async () => {
    await openLibrary({ kind: 'folder', id: 1 });
    world.trash.add(12);
    const swaps = [{ old: 12, new: 13, made: true, covers: [], banners: [], viewableFor: [], links: [] }];
    mockEmit('convert-done', { error: null, cancelled: false, failed: [], replaced: 1, converted: 1, created: [13], made: [], swaps });
    await until(() => !tiles().includes(12));
    await key('z', { ctrlKey: true });
    await until(() => tiles().includes(12) && !tiles().includes(13));
    await key('y', { ctrlKey: true });
    await until(() => tiles().includes(13) && !tiles().includes(12));
    expect(calls('convert_undo')[0][1]).toEqual({ swaps, made: [] });
  });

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
