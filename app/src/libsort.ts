// How a page of the library can be sorted: the viewer's orders (playlist.ts)
// and a few that only the library has. A list sorted in one of those opens in
// the viewer "as listed".

import type { Item } from './api';
import { sorted, type Entry, type Order } from './playlist';
import type { LibView } from './screens/Library';

type Own = 'longest' | 'mostViewed' | 'lastViewed' | 'leastViewed' | 'heaviest';
export type SortBy = Order | Own;

const BASE: { id: SortBy; label: string }[] = [
  { id: 'newest', label: 'Newest first' },
  { id: 'oldest', label: 'Oldest first' },
  { id: 'added', label: 'Recently added' },
  { id: 'nameAsc', label: 'Name A–Z' },
  { id: 'nameDesc', label: 'Name Z–A' },
  { id: 'largest', label: 'Largest first' },
];
const OWN: { id: Own; label: string }[] = [
  { id: 'longest', label: 'Longest first' },
  { id: 'lastViewed', label: 'Last viewed first' },
  { id: 'mostViewed', label: 'Most viewed first' },
  { id: 'leastViewed', label: 'Never viewed first' },
  { id: 'heaviest', label: 'Comes up most often first' },
];
const isOwn = (s: SortBy): s is Own => OWN.some((o) => o.id === s);

/** The order the viewer plays it in. */
export const playOrder = (s: SortBy): Order => (isOwn(s) ? 'listed' : s);

/** What a page is sorted by until you choose. */
export const usualSort = (v: LibView): SortBy => (v.kind === 'recent' || v.kind === 'arrived' ? 'added' : v.kind === 'continue' || v.kind === 'viewed' ? 'listed' : 'newest');

type Sortable = Entry & Pick<Item, 'durationMs' | 'views' | 'lastViewedAt'>;

export function sortItems<T extends Sortable>(list: T[], by: SortBy): T[] {
  if (!isOwn(by)) return sorted(list, by);
  const value: Record<Own, (i: T) => number> = {
    longest: (i) => i.durationMs ?? -1,
    mostViewed: (i) => i.views,
    lastViewed: (i) => i.lastViewedAt ?? 0,
    leastViewed: (i) => -i.views,
    heaviest: (i) => i.weight ?? 1,
  };
  const of = value[by];
  // (What comes out the same stays newest first.)
  return sorted(list, 'newest').sort((a, b) => of(b) - of(a));
}

/**
 * The page again after a change. By name a big page takes long to sort (a second for 85,000), so when things only left
 * it, or changed but kept their names, they keep the order they had (`was`).
 */
export function sortAgain<T extends Sortable>(list: T[], by: SortBy, was: { by: SortBy; list: T[] } | null): T[] {
  if (was?.by === by && (by === 'nameAsc' || by === 'nameDesc') && list.length <= was.list.length) {
    const now = new Map(list.map((i) => [i.key, i]));
    const kept: T[] = [];
    for (const old of was.list) {
      const i = now.get(old.key);
      if (i && i.name === old.name) kept.push(i);
    }
    if (kept.length === list.length) return kept;
  }
  return sortItems(list, by);
}

/** The sorts that mean something on this page, for what is on it. */
export function sortsFor(v: LibView, items: readonly Item[], now: SortBy): { id: SortBy; label: string; sepBefore?: boolean }[] {
  if (v.kind === 'timeline') return BASE.slice(0, 2);
  const fits: Record<Own, () => boolean> = {
    longest: () => items.some((i) => (i.durationMs ?? 0) > 0),
    lastViewed: () => v.kind !== 'viewed' && items.some((i) => i.lastViewedAt != null),
    mostViewed: () => items.some((i) => i.views > 0),
    leastViewed: () => v.kind !== 'viewed' && items.some((i) => i.views > 0),
    heaviest: () => items.some((i) => i.weight !== 1),
  };
  return [
    ...(usualSort(v) === 'listed' ? [{ id: 'listed' as const, label: sortLabel(v, 'listed') }] : []),
    ...BASE,
    ...OWN.filter((o) => o.id === now || fits[o.id]()).map((o, k) => (k === 0 ? { ...o, sepBefore: true } : o)),
  ];
}

export const sortLabel = (v: LibView, s: SortBy): string =>
  s === 'listed' ? (v.kind === 'continue' ? 'Last watched first' : 'Last viewed first') : [...BASE, ...OWN].find((o) => o.id === s)?.label ?? '';
