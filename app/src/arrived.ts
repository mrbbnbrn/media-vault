// What an import or the phone just brought in, and what its message offers for it:
// "Show them" (a page with exactly those), "Tag them", "Quick sort".

import { openLibraryView } from './folderlink';
import { onVaultClosed } from './vaultclosed';

/** The last few lots, by number (this unlock only: a page of them isn't kept with the tabs). */
const lots = new Map<number, number[]>();
let last = 0;

/** Remember these items: the number their page is opened with. */
export function keepArrived(ids: number[]): number {
  lots.set(++last, ids);
  for (const k of lots.keys()) {
    if (lots.size <= 20) break;
    lots.delete(k);
  }
  return last;
}
export const arrivedIds = (lot: number): number[] => lots.get(lot) ?? [];

/** The library: opens its tag window, or quick sort, for these. */
interface Host { tag: (ids: number[]) => void; sort: (ids: number[]) => void }
let host: Host | null = null;
export function setArrivedHost(h: Host | null) {
  host = h;
}

export function showArrived(ids: number[]) {
  openLibraryView({ kind: 'arrived', lot: keepArrived(ids) });
}
export function tagArrived(ids: number[]) {
  host?.tag(ids);
}
/** (Quick sort takes the whole window: out of the viewer or the settings first.) */
export function sortArrived(ids: number[]) {
  openLibraryView(null);
  host?.sort(ids);
}

onVaultClosed(() => lots.clear());
