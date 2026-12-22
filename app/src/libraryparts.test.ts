// The small rules behind the library window, each on its own.

import { afterEach, describe, expect, it, vi } from 'vitest';
import { unsavedText } from './components/Dialogs';
import { beginJob, clearJobs, endJob, importAsked, jobList, listenForJobs } from './jobs';
import { markedNote, noteMark, onlyVisible, resetMarks, startMarks, stillThere, toStoreOnce } from './lookmarks';
import { PlaySlots } from './playslots';
import { groupBy } from './screens/library/helpers';
import { sortAgain, sortItems } from './libsort';
import { nextAfter, sameIds } from './selection';
import { initialTabs, replaceView } from './tabs/tabs';
import { convertText, resultShows, showsResult } from './toolresults';
import { forgetVault, onVaultClosed } from './vaultclosed';
import { getAnchor, getScroll, rememberPlace, setAnchor, setScroll } from './viewmemory';
import { mock, mockEmit } from './apimock';
import type { ConvertDone } from './api';

describe('what is selected when things leave', () => {
  it('is the one after the last of them, or the one before at the end', () => {
    const order = [1, 2, 3, 4, 5];
    expect(nextAfter(order, new Set([2]))).toBe(3);
    expect(nextAfter(order, new Set([2, 4]))).toBe(5);
    expect(nextAfter(order, new Set([4, 5]))).toBe(3);
    expect(nextAfter(order, new Set([1, 2, 3, 4, 5]))).toBeNull();
    expect(nextAfter(order, new Set([9]))).toBeNull();
  });
  it('the same ids are the same selection', () => {
    expect(sameIds(new Set([1, 2]), new Set([2, 1]))).toBe(true);
    expect(sameIds(new Set([1, 2]), new Set([1, 3]))).toBe(false);
    expect(sameIds(new Set([1]), new Set([1, 2]))).toBe(false);
  });
});

describe('a page sorted by name, after a change', () => {
  type One = Parameters<typeof sortItems>[0][number] & { fav?: boolean };
  const one = (key: string, name: string, more: Partial<One> = {}): One => ({ key, name, added: 0, size: 1, durationMs: null, views: 0, lastViewedAt: null, ...more });
  const page = Array.from({ length: 20_000 }, (_, i) => one(String(i), `Picture ${(i * 7919) % 20_000} é.jpg`));
  const was = { by: 'nameAsc' as const, list: sortItems(page, 'nameAsc') };

  it('keeps its order when things leave it or change without a new name, and that is quick', () => {
    const next = page.filter((x) => x.key !== '5').map((x) => (x.key === '7' ? { ...x, fav: true } : x));
    const t = performance.now();
    const again = sortAgain(next, 'nameAsc', was);
    const quick = performance.now() - t;
    const t2 = performance.now();
    const fresh = sortItems(next, 'nameAsc');
    expect(quick).toBeLessThan(performance.now() - t2);
    expect(again).toEqual(fresh);
    expect(again.find((x) => x.key === '7')?.fav).toBe(true);
  });
  it('is sorted anew when one got another name, came in, or the sort is another', () => {
    const few = [one('1', 'a'), one('2', 'b'), one('3', 'c')];
    const w = { by: 'nameAsc' as const, list: few };
    const names = (l: One[]) => l.map((x) => x.name).join('');
    expect(names(sortAgain([few[0], { ...few[1], name: 'z' }, few[2]], 'nameAsc', w))).toBe('acz');
    expect(names(sortAgain([few[2], one('4', 'aa'), few[0]], 'nameAsc', w))).toBe('aaac');
    expect(names(sortAgain(few, 'nameDesc', w))).toBe('cba');
  });
});

it('grouping a very large selection takes no time to speak of, and keeps the order', () => {
  const ids = Array.from({ length: 60_000 }, (_, i) => i);
  const t = performance.now();
  const g = groupBy(ids, (id) => id % 2);
  // (Copying the list for every item took seconds.)
  expect(performance.now() - t).toBeLessThan(500);
  expect(g.get(1)!.slice(0, 3)).toEqual([1, 3, 5]);
  expect(g.get(0)).toHaveLength(30_000);
});

describe('a click beside a window', () => {
  const box = (value: string) => ({ value }) as HTMLInputElement;
  it('finds text typed and not used yet', () => {
    const name = box('Holiday');
    const before = new Map([[name, 'Holiday']]);
    expect(unsavedText([name], before)).toBeNull();
    name.value = 'Holiday 2019';
    expect(unsavedText([name], before)).toBe(name);
    // Emptied counts too; so does a box that came later, once something is in it.
    name.value = '';
    expect(unsavedText([name], before)).toBe(name);
    expect(unsavedText([box('')], before)).toBeNull();
  });
});

describe('look-alikes', () => {
  afterEach(resetMarks);
  const g = (...groups: number[][]) => groups.map((x) => x.map((id) => ({ id, favourite: false, folderId: 1, size: 100 })));

  it('everything but the best is marked; what you unmarked stays so when the groups are made again', () => {
    expect([...startMarks(g([1, 2, 3], [4, 5]))]).toEqual([2, 3, 5]);
    noteMark(3, false);
    expect([...startMarks(g([1, 2, 3, 6]))]).toEqual([2, 6]);
    noteMark(3, true);
    expect([...startMarks(g([1, 2, 3]))]).toEqual([2, 3]);
    noteMark(2, false);
    resetMarks();
    expect([...startMarks(g([1, 2, 3]))]).toEqual([2, 3]);
  });

  it('a favourite never starts out marked, and on Loose nothing does', () => {
    const [group] = g([1, 2, 3]);
    group[1].favourite = true;
    expect([...startMarks([group])]).toEqual([3]);
    expect([...startMarks([group], { loose: true })]).toEqual([]);
  });

  it('exact copies in different folders stay: only a second one in the same folder is marked', () => {
    // 1 and 4 in one folder, 2 and 5 in another, 3 looks alike but is another file.
    const [group] = g([1, 2, 3, 4, 5]);
    group[1].folderId = group[4].folderId = 2;
    const same = (id: number) => (id === 3 ? null : 1);
    expect([...startMarks([group], { same })]).toEqual([3, 4, 5]);
    // All in one folder: as ever, all but the best.
    expect([...startMarks(g([1, 2]), { same: () => 1 })]).toEqual([2]);
  });

  it('the question before deleting names favourites and folders that lose their copy', () => {
    const groups = g([1, 2, 3], [4, 5]);
    groups[0][1].favourite = true;
    groups[0][2].folderId = 2;
    expect(markedNote(groups, new Set([5]))).toBe('');
    expect(markedNote(groups, new Set([2, 3]))).toBe('1 is a favourite, 1 is in a folder where no copy stays');
    expect(markedNote(groups, new Set([4, 5]))).toBe('in 1 group nothing is kept at all');
  });

  it('only what isn’t marked is stored once', () => {
    expect(toStoreOnce(g([1, 2, 3], [4, 5]), new Set([3, 5]))).toEqual({ groups: [[1, 2]], bytes: 100 });
  });

  it('what went to the trash leaves its group, and a lone picture is no group', () => {
    const groups = g([1, 2, 3], [4, 5]);
    expect(stillThere(groups, new Set([1, 3, 4]))).toEqual(g([1, 3]));
    expect(stillThere(groups, new Set([1, 2, 3, 4, 5]))).toBe(groups);
  });

  it('nothing you can’t see stays marked', () => {
    expect([...onlyVisible(new Set([2, 5]), g([1, 2]))!]).toEqual([2]);
    expect(onlyVisible(new Set([2]), g([1, 2]))).toBeNull();
  });
});

describe('covers that play', () => {
  it('at most so many at once; one that leaves hands its turn on', () => {
    const s = new PlaySlots(2);
    const told: number[] = [];
    for (const id of [1, 2, 3, 4]) s.subscribe(id, () => told.push(id));
    for (const id of [1, 2, 3, 4]) s.want(id);
    expect([1, 2, 3, 4].filter((id) => s.plays(id))).toEqual([1, 2]);
    expect(told).toEqual([1, 2]);
    s.leave(1);
    expect([1, 2, 3, 4].filter((id) => s.plays(id))).toEqual([2, 3]);
    expect(told).toEqual([1, 2, 1, 3]);
    s.leave(4);
    s.leave(2);
    expect([1, 2, 3, 4].filter((id) => s.plays(id))).toEqual([3]);
  });
});

describe('the vault closed', () => {
  it('everything registered forgets, also when one of them fails', () => {
    const gone: string[] = [];
    const quiet = vi.spyOn(console, 'error').mockImplementation(() => {});
    const off = [onVaultClosed(() => { throw new Error('x'); }), onVaultClosed(() => gone.push('second'))];
    forgetVault();
    expect(gone).toEqual(['second']);
    off.forEach((f) => f());
    forgetVault();
    expect(gone).toEqual(['second']);
    quiet.mockRestore();
  });

  it('scroll places go, and a place still waiting to be saved is not written into the next vault', async () => {
    vi.useFakeTimers();
    const call = vi.spyOn(mock, 'call').mockResolvedValue(null as never);
    setScroll('v', 300);
    setAnchor('v', { sel: '[data-item="5"]', offset: 4 });
    rememberPlace({ view: { kind: 'folder', id: 7 }, item: 5 });
    forgetVault();
    await vi.advanceTimersByTimeAsync(5000);
    expect([getScroll('v'), getAnchor('v')]).toEqual([0, null]);
    expect(call).not.toHaveBeenCalled();
    call.mockRestore();
    vi.useRealTimers();
  });
});

describe('an import that was asked for', () => {
  listenForJobs();
  afterEach(clearJobs);
  const report = (job: number) => ({ job, imported: 1, duplicates: 0, skippedCount: 0, failed: [], bytes: 1, seconds: 1, cancelled: false });
  const running = () => jobList().filter((j) => !j.endedAt);

  it('shows at once, and what it waits for', () => {
    beginJob({ id: 'check', label: 'Checking for damage', long: true });
    importAsked(71);
    expect(running().find((j) => j.id === 'import-71')?.detail).toBe('Waiting for: Checking for damage');
    endJob('check');
    mockEmit('import-progress', { job: 71, done: 1, total: 5, source: 'a' });
    expect(running()).toHaveLength(1);
    expect(running()[0]).toMatchObject({ id: 'import-71', done: 1, total: 5, detail: 'a' });
    mockEmit('import-done', report(71));
    expect(running()).toEqual([]);
  });

  it('one that was done before its number came back leaves nothing running', () => {
    mockEmit('import-done', report(72));
    importAsked(72);
    expect(running()).toEqual([]);
  });
});

describe('a conversion whose window was closed', () => {
  const done = (d: Partial<ConvertDone>) => ({ converted: 0, replaced: 0, created: [], failed: [], cancelled: false, error: null, ...d }) as ConvertDone;
  it('is told by the library, unless the window is there to say it', () => {
    expect(resultShows('convert')).toBe(false);
    const closed = showsResult('convert');
    expect(resultShows('convert')).toBe(true);
    closed();
    closed();
    expect(resultShows('convert')).toBe(false);
  });
  it('says what was made, what moved and what failed', () => {
    expect(convertText(done({ converted: 2, replaced: 1 }))).toEqual(['Converting finished: 2 new items saved next to the originals, 1 original moved to the trash.', 'done']);
    expect(convertText(done({ converted: 1, failed: [['a', 'b']] }))).toEqual(['Converting finished: 1 new item saved next to the original. 1 item couldn’t be converted.', 'problem']);
    expect(convertText(done({ error: 'no room' }))[1]).toBe('problem');
  });
});

it('going back to the page a tab already shows changes nothing (the library stays as it is)', () => {
  const s = initialTabs({ kind: 'folder', id: 3 });
  expect(replaceView(s, { kind: 'folder', id: 3 })).toBe(s);
  expect(replaceView(s, { kind: 'folder', id: 4 })).not.toBe(s);
});
