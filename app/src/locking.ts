// Locking by hand, and what the window says when the library can't be saved:
// the changes are then only in memory, and locking or closing would lose them.

import { api, type SaveTrouble, type Strays, type Unsaved } from './api';
import { formatBytes } from './theme';
import { plural } from './undo';

let ask: ((why: string) => void) | null = null;

/** Set by SaveGuard: shows "The last changes can't be saved" with the reason. */
export function setUnsavedAsker(f: ((why: string) => void) | null) {
  ask = f;
}

const first = new Set<() => void>();
/** Run `f` just before this window locks the vault (send what isn't sent yet; the lock doesn't wait for it). Returns how to take it off. */
export function beforeLock(f: () => void): () => void {
  first.add(f);
  return () => void first.delete(f);
}

/**
 * Lock the vault. When the last changes can't be saved, nothing is locked and
 * the window asks first; `force` locks anyway. (The panic key and locking by
 * itself never ask.)
 */
export async function lockVault(force = false): Promise<void> {
  for (const f of [...first]) f();
  const why = await api.lock(force);
  if (why) {
    if (ask) ask(why);
    else await api.lock(true);
  }
}

function clock(ms: number): string {
  return new Date(ms).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
}

/** The red bar while saving doesn't work. */
export function troubleText(t: SaveTrouble): string {
  if (t.ask) return `${t.why} You can look around meanwhile. Put that right and try again, or go on without the old one.`;
  const kept = t.gone || /changes are kept/.test(t.why) ? '' : ' Your changes are kept while the app stays open, and saving is tried again by itself.';
  return `Nothing has been saved since ${clock(t.since)}. ${t.why}${kept}`;
}

/** On the start screen: the last changes of a vault were lost. */
export function unsavedText(u: Unsaved): string {
  const day = new Date(u.at).toLocaleDateString(undefined, { day: 'numeric', month: 'long' });
  const lost = u.at - u.since >= 60_000 ? `What you changed in “${u.name}” between ${clock(u.since)} and ${clock(u.at)} on ${day} couldn't be saved.` : `The last changes in “${u.name}” (${day}, ${clock(u.at)}) couldn't be saved.`;
  return `${lost} ${u.why} Your pictures and videos themselves are still in the vault.`;
}

/** Files without an item, and items without a file: one sentence each. */
export function straysText(s: Pick<Strays, 'count' | 'bytes' | 'missing'>): string {
  const parts: string[] = [];
  if (s.count > 0) parts.push(`${plural(s.count, 'file')} in the vault (${formatBytes(s.bytes)}) ${s.count === 1 ? 'belongs' : 'belong'} to no picture or video in the library.`);
  if (s.missing > 0) parts.push(`The ${s.missing === 1 ? 'file' : 'files'} of ${plural(s.missing, 'item')} ${s.missing === 1 ? "isn't" : "aren't"} in the vault any more.`);
  return parts.join(' ');
}
