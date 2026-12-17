// The library's Filter button: what can be chosen, how a choice is written on
// its chip, and how it travels with the page. The choices are part of the page
// itself (`LibView.filter`), so Back, tabs, sorting, playing and selecting all
// work with them; the rows come from the library with the filter already
// applied (narrow.rs). A filter lasts until it is taken off or the vault locks.

import type { ItemFilter, Kind, Narrow, Span } from './api';
import type { LibView } from './screens/Library';

/** One choice of a row: its words, and what it sets. */
export interface Choice<T> { label: string; value: T; hint?: string }

export const FILTER_KINDS: Choice<Kind>[] = [
  { label: 'Pictures', value: 'image' },
  { label: 'GIFs', value: 'gif' },
  { label: 'Videos', value: 'video' },
  { label: 'Music', value: 'audio' },
  { label: 'PDFs', value: 'pdf' },
  { label: 'Text files', value: 'text' },
  { label: 'Other files', value: 'file' },
];
export const FILTER_SHAPES: Choice<NonNullable<Narrow['shape']>>[] = [
  { label: 'Upright', value: 'upright' },
  { label: 'Sideways', value: 'sideways' },
  { label: 'Square', value: 'square' },
];
export const FILTER_WEIGHTS: Choice<NonNullable<Narrow['weight']>>[] = [
  { label: 'Weight 0', value: 'never', hint: 'Never comes up in random play' },
  { label: 'Under 1', value: 'less', hint: 'Comes up less often' },
  { label: 'Weight 1', value: 'usual', hint: 'What everything starts with' },
  { label: 'Over 1', value: 'more', hint: 'Comes up more often' },
];
const MB = 1_000_000;
export const FILTER_SIZES: Choice<Span>[] = [
  { label: 'Under 1 MB', value: [null, MB] },
  { label: '1–10 MB', value: [MB, 10 * MB] },
  { label: '10–100 MB', value: [10 * MB, 100 * MB] },
  { label: '100 MB–1 GB', value: [100 * MB, 1000 * MB] },
  { label: 'Over 1 GB', value: [1000 * MB, null] },
];
export const FILTER_LENGTHS: Choice<Span>[] = [
  { label: 'Under 30 s', value: [null, 30_000] },
  { label: '30 s–5 min', value: [30_000, 300_000] },
  { label: '5–20 min', value: [300_000, 1_200_000] },
  { label: 'Over 20 min', value: [1_200_000, null] },
];

// ---- dates ---------------------------------------------------------------------------------------

const secs = (d: Date) => Math.floor(d.getTime() / 1000);
/** Midnight `days` from today's (whole days: some are 23 or 25 hours long). */
const day = (now: Date, days: number) => new Date(now.getFullYear(), now.getMonth(), now.getDate() + days);

export function filterDates(now = new Date()): Choice<Span>[] {
  const year = (y: number): Span => [secs(new Date(y, 0, 1)), secs(new Date(y + 1, 0, 1))];
  return [
    { label: 'Last 7 days', value: [secs(day(now, -6)), null] },
    { label: 'Last 30 days', value: [secs(day(now, -29)), null] },
    { label: 'This year', value: year(now.getFullYear()) },
    { label: 'Last year', value: year(now.getFullYear() - 1) },
  ];
}

/** "2026-03-05" as typed in a date box, for one side of the span (the last day counts whole). */
export function dateSide(text: string, side: 0 | 1): number | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(text);
  // (While a year is being typed the box says 0002, 0020…: not a date to look for yet.)
  if (!m || Number(m[1]) < 1800) return null;
  return secs(new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]) + side));
}
/** The day a side stands for, as a date box writes it. */
export function dateText(v: number | null | undefined, side: 0 | 1): string {
  if (v == null) return '';
  const d = new Date(v * 1000);
  const s = new Date(d.getFullYear(), d.getMonth(), d.getDate() - side);
  return `${String(s.getFullYear()).padStart(4, '0')}-${String(s.getMonth() + 1).padStart(2, '0')}-${String(s.getDate()).padStart(2, '0')}`;
}

// ---- the filter as a whole -------------------------------------------------------------------------

export const sameSpan = (a: Span | undefined, b: Span | undefined) => (a?.[0] ?? null) === (b?.[0] ?? null) && (a?.[1] ?? null) === (b?.[1] ?? null);

/** Only what is really chosen, always written in the same order (so the same filter is the same page); undefined: nothing is. */
export function tidy(f: Narrow | undefined): Narrow | undefined {
  if (!f) return undefined;
  const out: Narrow = {};
  const span = (s: Span | undefined) => (s && (s[0] != null || s[1] != null) ? s : undefined);
  const kinds = FILTER_KINDS.map((k) => k.value).filter((k) => f.kinds?.includes(k));
  if (kinds.length && kinds.length < FILTER_KINDS.length) out.kinds = kinds;
  if (f.favourite != null) out.favourite = f.favourite;
  if (f.untagged) out.untagged = true;
  if (f.opened != null) out.opened = f.opened;
  if (span(f.taken)) out.taken = f.taken;
  if (f.shape) out.shape = f.shape;
  if (span(f.length)) out.length = f.length;
  if (span(f.size)) out.size = f.size;
  if (f.weight) out.weight = f.weight;
  if (f.noted) out.noted = true;
  return Object.keys(out).length ? out : undefined;
}

export interface FilterChip { key: keyof Narrow; label: string }

const named = (list: Choice<Span>[], v: Span) => list.find((c) => sameSpan(c.value, v))?.label;

/** What is on, in words: one chip each. */
export function chipsOf(f: Narrow | undefined, now = new Date()): FilterChip[] {
  if (!f) return [];
  const out: FilterChip[] = [];
  const add = (key: keyof Narrow, label: string | undefined) => label && out.push({ key, label });
  if (f.kinds) add('kinds', FILTER_KINDS.filter((k) => f.kinds!.includes(k.value)).map((k) => k.label).join(', '));
  if (f.favourite != null) add('favourite', f.favourite ? 'Favourites' : 'Not favourites');
  if (f.untagged) add('untagged', 'No tags');
  if (f.opened != null) add('opened', f.opened ? 'Opened before' : 'Never opened');
  if (f.taken) {
    const say = (v: number, side: 0 | 1) => new Date(`${dateText(v, side)}T12:00`).toLocaleDateString(undefined, { day: 'numeric', month: 'short', year: 'numeric' });
    const [from, to] = f.taken;
    add('taken', named(filterDates(now), f.taken)
      ?? (from != null && to != null ? `${say(from, 0)} – ${say(to, 1)}` : from != null ? `From ${say(from, 0)}` : to != null ? `Until ${say(to, 1)}` : undefined));
  }
  if (f.shape) add('shape', FILTER_SHAPES.find((c) => c.value === f.shape)?.label);
  if (f.length) add('length', named(FILTER_LENGTHS, f.length));
  if (f.size) add('size', named(FILTER_SIZES, f.size));
  if (f.weight) add('weight', { never: 'Weight 0', less: 'Weight under 1', usual: 'Weight 1', more: 'Weight over 1' }[f.weight]);
  if (f.noted) add('noted', 'With a note');
  return out;
}

/** The filter without one of its chips. */
export const without = (f: Narrow | undefined, key: keyof Narrow): Narrow | undefined => tidy({ ...f, [key]: undefined });

/** Only things of one type are chosen, nothing else: that type in words ("videos"), for an empty page. */
export function onlyKindWord(f: Narrow | undefined): string | null {
  const chips = chipsOf(f);
  if (chips.length !== 1 || chips[0].key !== 'kinds' || f!.kinds!.length > 2) return null;
  return f!.kinds!.map((k) => FILTER_KINDS.find((c) => c.value === k)!.label).map((l) => (/^[A-Z]{2}/.test(l) ? l : l.toLowerCase())).join(' or ');
}

// ---- pages ---------------------------------------------------------------------------------------------

/** Pages with the Filter button. */
export const canFilter = (v: LibView) =>
  ['folder', 'all', 'favourites', 'recent', 'viewed', 'timeline', 'search', 'similar', 'continue'].includes(v.kind);

/** The same page with this filter (or with none). */
export function withFilter(v: LibView, f: Narrow | undefined): LibView {
  const { filter: _, ...page } = v;
  const t = canFilter(v) ? tidy(f) : undefined;
  return (t ? { ...page, filter: t } : page) as LibView;
}
/** The page without its filter. */
export const bare = (v: LibView): LibView => (v.filter ? withFilter(v, undefined) : v);

/** What a page asks the library for, its filter included (null: the page has its own way). */
export function pageQuery(v: LibView): ItemFilter | null {
  const q = ((): ItemFilter | null => {
    switch (v.kind) {
      case 'folder': return { folder: v.id };
      case 'all': return {};
      case 'timeline': return v.person != null ? { people: [v.person] } : {};
      case 'favourites': return { favouritesOnly: true };
      case 'recent': return { recentDays: 14 };
      case 'viewed': return { viewed: true };
      case 'search': return searchQuery(v);
      default: return null;
    }
  })();
  return q && v.filter ? { ...q, narrow: v.filter } : q;
}

/** A search, everywhere or inside one folder (its subfolders too). */
export const searchQuery = (v: { tags: string[]; names: string[]; people?: number[]; within?: number }): ItemFilter => ({
  tags: v.tags, names: v.names, people: v.people ?? [], ...(v.within != null ? { folder: v.within, recursive: true } : {}),
});
