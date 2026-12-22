// A PDF opens at the page you were on last time, as videos carry on where you left off. Kept in the
// vault's encrypted settings, by item number; the page itself, never anything of what is on it.

import { api } from './api';
import { onVaultClosed } from './vaultclosed';

const KEY = 'pdfPages';
/** The PDFs remembered (the ones read last). */
const MOST = 300;
const SOON_MS = 1500;

/** Item number → page; the one read last at the end. */
let pages: Map<number, number> | null = null;
let loading: Promise<Map<number, number>> | null = null;
let timer: ReturnType<typeof setTimeout> | null = null;

function parse(raw: string | null): Map<number, number> {
  try {
    const v = JSON.parse(raw ?? '[]') as unknown;
    return new Map(Array.isArray(v) ? v.filter((x): x is [number, number] => Array.isArray(x) && Number.isInteger(x[0]) && Number.isInteger(x[1]) && x[1] > 1) : []);
  } catch {
    return new Map();
  }
}

function load(): Promise<Map<number, number>> {
  if (pages) return Promise.resolve(pages);
  if (loading) return loading;
  const p: Promise<Map<number, number>> = api.uiGet(KEY).then((raw) => {
    const got = parse(raw);
    if (loading === p) {
      pages = got;
      loading = null;
    }
    return got;
  }, (e) => {
    if (loading === p) loading = null;
    throw e;
  });
  loading = p;
  return p;
}

/** The page to open it at (1: the start). */
export const pdfPage = (id: number): Promise<number> => load().then((m) => m.get(id) ?? 1, () => 1);

function save() {
  if (timer) clearTimeout(timer);
  timer = null;
  if (pages) api.uiSet(KEY, JSON.stringify([...pages])).catch(() => {});
}

/** You are at this page now. The first one, or the end (read through), is nothing to come back to. */
export function notePdfPage(id: number, page: number, of: number) {
  // (Not read yet, or the vault can't say: what is kept there is never replaced.)
  if (!pages) return;
  const keep = page > 1 && page < of ? page : undefined;
  if (pages.get(id) === keep) return;
  pages.delete(id);
  if (keep) pages.set(id, keep);
  while (pages.size > MOST) pages.delete(pages.keys().next().value!);
  if (timer) clearTimeout(timer);
  timer = setTimeout(save, SOON_MS);
}

onVaultClosed(() => {
  if (timer) clearTimeout(timer);
  timer = null;
  pages = loading = null;
});
