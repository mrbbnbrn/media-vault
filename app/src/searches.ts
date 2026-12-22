// Your last searches, offered when the search box is opened. Kept in the vault
// (they can name people and folders), forgotten by the window when it locks.

import { api } from './api';
import { onVaultClosed } from './vaultclosed';

export interface Search {
  tags: string[];
  names: string[];
  people: number[];
  /** Only inside this folder (its subfolders too). */
  within?: number;
}

/** What to look for in the names: each word on its own (all of them must be there), "text in quotes" as it stands. */
export function nameWords(text: string): string[] {
  const out: string[] = [];
  for (const m of text.matchAll(/["“”„]([^"“”„]*)["“”„]?|[^\s"“”„]+/g)) {
    const w = (m[1] ?? m[0]).trim().replace(/^["“”„]$/, '');
    if (w && !out.includes(w)) out.push(w);
  }
  return out;
}

const KEY = 'searches';
const MOST = 8;
let list: Search[] = [];
let loading: Promise<void> | null = null;
onVaultClosed(() => {
  list = [];
  loading = null;
});

const same = (a: Search, b: Search) => JSON.stringify(clean(a)) === JSON.stringify(clean(b));
const all = <T,>(part: T[], of: T[]) => part.every((x) => of.includes(x));
/** Everything `a` asks for, `b` asks for too. */
const partOf = (a: Search, b: Search) => (a.within ?? b.within) === b.within && all(a.tags, b.tags) && all(a.names, b.names) && all(a.people, b.people);

const strings = (x: unknown) => (Array.isArray(x) ? x.filter((y): y is string => typeof y === 'string') : []);
const ids = (x: unknown) => (Array.isArray(x) ? x.filter((y): y is number => typeof y === 'number' && Number.isSafeInteger(y)) : []);
function clean(x: Partial<Search> | null): Search {
  return { tags: strings(x?.tags), names: strings(x?.names), people: ids(x?.people), ...(typeof x?.within === 'number' ? { within: x.within } : {}) };
}
const any = (s: Search) => s.tags.length + s.names.length + s.people.length > 0;

/** The last searches, newest first. */
export async function lastSearches(): Promise<Search[]> {
  loading ??= api.uiGet(KEY).then((raw) => {
    const read = raw ? (JSON.parse(raw) as unknown) : [];
    // (One made before they were read stays on top.)
    for (const s of Array.isArray(read) ? read.map(clean).filter(any) : []) if (!list.some((x) => same(x, s))) list.push(s);
    list = list.slice(0, MOST);
  }).catch(() => {});
  await loading;
  return list;
}

const keep = () => api.uiSet(KEY, JSON.stringify(list)).catch(() => {});

/** The list with one more: a search narrowed down takes the place of what it came from, one widened again changes nothing. */
export function withSearch(was: Search[], s: Search): Search[] {
  const me = clean(s);
  if (!any(me) || (was[0] && partOf(me, was[0]))) return was;
  return [me, ...was.filter((x, i) => !same(x, me) && !(i === 0 && partOf(x, me)))].slice(0, MOST);
}

export async function noteSearch(s: Search) {
  await lastSearches();
  const next = withSearch(list, s);
  if (next === list) return;
  list = next;
  await keep();
}

/** Forget them all. Returns how to bring them back. */
export async function forgetSearches(): Promise<() => Promise<void>> {
  const was = await lastSearches();
  list = [];
  await keep();
  return async () => {
    list = [...list, ...was.filter((s) => !list.some((x) => same(x, s)))].slice(0, MOST);
    await keep();
  };
}
