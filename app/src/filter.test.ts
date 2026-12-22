import { describe, expect, it, vi } from 'vitest';
import { api, type Narrow } from './api';
import { bare, chipsOf, dateSide, dateText, filterDates, FILTER_KINDS, onlyKindWord, pageQuery, tidy, withFilter, without } from './filter';
import { dayGroups } from './gridlayout';
import { playOrder, sortItems, sortsFor } from './libsort';
import { forgetSearches, lastSearches, nameWords, noteSearch, withSearch } from './searches';
import { goBack, initialTabs, navigate, refine, restoreTabs, serializeTabs, type TabsState } from './tabs/tabs';
import { forgetVault } from './vaultclosed';
import type { LibView } from './screens/Library';

const now = new Date(2026, 2, 5, 15, 30); // Thursday 5 March 2026
const at = (y: number, m: number, d: number, h = 0) => Math.floor(new Date(y, m - 1, d, h).getTime() / 1000);

describe('the filter itself', () => {
  it('the same choices are the same filter, whatever order they were made in', () => {
    const a = tidy({ opened: false, kinds: ['video', 'image'], size: [null, null], untagged: false });
    const b = tidy({ kinds: ['image', 'video'], opened: false });
    expect(JSON.stringify(a)).toBe(JSON.stringify(b));
    expect(tidy({ kinds: [], taken: [null, null] })).toBeUndefined();
    expect(tidy({ kinds: FILTER_KINDS.map((k) => k.value) })).toBeUndefined(); // every type: no filter
  });

  it('a chip for each choice, and one taken off leaves the others', () => {
    const f: Narrow = { kinds: ['video', 'gif'], favourite: false, taken: filterDates(now)[3].value, size: [1_000_000, 10_000_000], weight: 'never' };
    expect(chipsOf(f, now).map((c) => c.label)).toEqual(['GIFs, Videos', 'Not favourites', 'Last year', '1–10 MB', 'Never comes up']);
    expect(Object.keys(without(f, 'kinds')!)).toEqual(['favourite', 'taken', 'size', 'weight']);
    expect(without({ opened: false }, 'opened')).toBeUndefined();
  });

  it('names the type on an empty page only when nothing else is chosen', () => {
    expect(onlyKindWord({ kinds: ['video'] })).toBe('videos');
    expect(onlyKindWord({ kinds: ['image', 'gif'] })).toBe('pictures or GIFs');
    expect(onlyKindWord({ kinds: ['video'], opened: false })).toBeNull();
  });

  it('dates: whole days, today included, the last day of a span too', () => {
    const [week, , year, last] = filterDates(now).map((c) => c.value);
    expect(week).toEqual([at(2026, 2, 27), null]);
    expect([year, last]).toEqual([[at(2026, 1, 1), at(2027, 1, 1)], [at(2025, 1, 1), at(2026, 1, 1)]]);
    const day: [number | null, number | null] = [dateSide('2026-03-01', 0), dateSide('2026-03-04', 1)];
    expect(day).toEqual([at(2026, 3, 1), at(2026, 3, 5)]);
    expect([dateText(day[0], 0), dateText(day[1], 1)]).toEqual(['2026-03-01', '2026-03-04']);
    expect([dateSide('0202-03-01', 0), dateSide('', 0)]).toEqual([null, null]); // a year half typed
  });
});

describe('pages with a filter', () => {
  const beach: LibView = { kind: 'folder', id: 5 };
  it('carry it in what they ask for, and lose it without a trace', () => {
    const v = withFilter(beach, { untagged: true });
    expect(pageQuery(v)).toEqual({ folder: 5, narrow: { untagged: true } });
    expect(JSON.stringify(withFilter(v, undefined))).toBe(JSON.stringify(beach));
    expect(withFilter({ kind: 'stats' }, { untagged: true })).toEqual({ kind: 'stats' });
    expect(pageQuery({ kind: 'search', tags: ['sea'], names: [], people: [], within: 5 })).toEqual({ tags: ['sea'], names: [], people: [], folder: 5, recursive: true });
  });

  const view = (s: TabsState) => s.tabs[0].view;
  it('Back takes the filter off, however many choices were tried', () => {
    let s = navigate(initialTabs(), beach);
    for (const f of [{ opened: false }, { opened: false, favourite: true }, { favourite: true }] as Narrow[]) s = refine(s, withFilter(view(s), f));
    expect(view(s).filter).toEqual({ favourite: true });
    expect(view(goBack(s)!)).toEqual(beach);
    // Taken off with the chips: the step it made is gone as well.
    const off = refine(s, bare(view(s)));
    expect([view(off), off.tabs[0].back]).toEqual([beach, [{ kind: 'folders' }]]);
  });

  it('a filter is not kept over a lock', () => {
    let s = navigate(initialTabs(), beach);
    s = refine(s, withFilter(beach, { opened: false }));
    s = navigate(s, { kind: 'search', tags: [], names: ['x'], people: [], within: 5 });
    const back = restoreTabs(serializeTabs(s))!;
    expect(back.tabs[0]).toMatchObject({ view: { kind: 'search', names: ['x'], within: 5 }, back: [{ kind: 'folders' }, beach] });
  });
});

describe('sorting', () => {
  const it0 = { name: 'a', added: 0, size: 1, weight: 1, durationMs: null as number | null, views: 0, lastViewedAt: null as number | null };
  const list = [
    { ...it0, key: 'old', date: 1, durationMs: 9, views: 2, lastViewedAt: 50 }, { ...it0, key: 'new', date: 3, weight: 4 },
    { ...it0, key: 'mid', date: 2, durationMs: 5, views: 7, lastViewedAt: 40 }, { ...it0, key: 'newest', date: 4 },
  ];
  const by = (s: Parameters<typeof sortItems>[1]) => sortItems(list, s).map((i) => i.key);
  it('each does what it says; what is equal stays newest first', () => {
    expect(by('longest')).toEqual(['old', 'mid', 'newest', 'new']);
    expect(by('mostViewed')).toEqual(['mid', 'old', 'newest', 'new']);
    expect(by('leastViewed')).toEqual(['newest', 'new', 'old', 'mid']);
    expect(by('lastViewed')).toEqual(['old', 'mid', 'newest', 'new']);
    expect(by('heaviest')).toEqual(['new', 'newest', 'mid', 'old']);
    expect([playOrder('longest'), playOrder('nameAsc')]).toEqual(['listed', 'nameAsc']);
  });

  it('a page offers the ones that mean something there', () => {
    const items = list as never[];
    const ids = (v: LibView, l = items) => sortsFor(v, l, 'newest').map((s) => s.id);
    expect(ids({ kind: 'timeline' })).toEqual(['newest', 'oldest']);
    expect(ids({ kind: 'all' }, [])).not.toContain('longest');
    expect(ids({ kind: 'all' })).toEqual(expect.arrayContaining(['longest', 'lastViewed', 'mostViewed', 'leastViewed', 'heaviest']));
    const viewed = ids({ kind: 'viewed' });
    expect([viewed[0], viewed.includes('lastViewed'), viewed.includes('leastViewed')]).toEqual(['listed', false, false]);
    // The one in use is always there, so the menu can show it.
    expect(sortsFor({ kind: 'all' }, [], 'longest').some((s) => s.id === 'longest')).toBe(true);
  });
});

it('Recently viewed has a header per day', () => {
  const g = dayGroups([at(2026, 3, 5, 14), at(2026, 3, 5, 1), at(2026, 3, 4, 23), at(2026, 3, 1, 9), at(2025, 3, 1, 9)], now);
  expect(g.map((x) => x.start)).toEqual([0, 2, 3, 4]);
  expect(g.slice(0, 2).map((x) => x.label)).toEqual(['Today', 'Yesterday']);
  expect(g[3].label).toContain('2025');
  expect(dayGroups([])).toEqual([]);
});

it('a name search: every word on its own, what is in quotes together', () => {
  expect(nameWords('  beach  2019 ')).toEqual(['beach', '2019']);
  expect(nameWords('"new york" 2019 “old town”')).toEqual(['new york', '2019', 'old town']);
  expect(nameWords('beach "new yo')).toEqual(['beach', 'new yo']); // (still being typed)
  expect(nameWords('5"x7" beach beach')).toEqual(['5', 'x7', 'beach']);
  expect([nameWords('"'), nameWords('" "'), nameWords(' ')]).toEqual([[], [], []]);
});

describe('the last searches', () => {
  const s = (names: string[], more = {}) => ({ tags: [], names, people: [], ...more });
  it('narrowing down replaces, widening again adds nothing, the same one moves up', () => {
    let l = withSearch([], s(['sea']));
    l = withSearch(l, s(['sea', 'boat']));
    l = withSearch(l, s(['sea']));
    expect(l).toEqual([s(['sea', 'boat'])]);
    l = withSearch(withSearch(l, s(['cat'])), s(['sea', 'boat']));
    expect(l.map((x) => x.names)).toEqual([['sea', 'boat'], ['cat']]);
    // The same words in one folder are another search.
    expect(withSearch([s(['cat'], { within: 3 })], s(['cat'], { within: 4 }))).toHaveLength(2);
    for (let i = 0; i < 20; i++) l = withSearch(l, s([`n${i}`]));
    expect(l).toHaveLength(8);
  });

  it('are kept in the vault, can be forgotten (and brought back), and another vault never sees them', async () => {
    let vault: Record<string, string> = {};
    vi.spyOn(api, 'uiGet').mockImplementation(async (k) => vault[k] ?? null);
    vi.spyOn(api, 'uiSet').mockImplementation(async (k, v) => { vault[k] = v; });
    forgetVault();
    await noteSearch(s(['sea']));
    await noteSearch(s(['cat']));
    forgetVault(); // (Locked, and opened again.)
    expect((await lastSearches()).map((x) => x.names[0])).toEqual(['cat', 'sea']);
    const back = await forgetSearches();
    expect(await lastSearches()).toEqual([]);
    await noteSearch(s(['dog']));
    await back();
    expect((await lastSearches()).map((x) => x.names[0])).toEqual(['dog', 'cat', 'sea']);
    forgetVault();
    vault = {};
    expect(await lastSearches()).toEqual([]);
    // Something broken in there is no search, and no error.
    forgetVault();
    vault = { searches: '[null, {"names": "x"}, {"names": ["sea", 3], "within": "4"}]' };
    expect(await lastSearches()).toEqual([s(['sea'])]);
    vi.restoreAllMocks();
  });
});
