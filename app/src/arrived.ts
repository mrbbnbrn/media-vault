// What an import or the phone just brought in, and what its message offers for it:
// "Show them" (a page with exactly those), "Tag them", "Quick sort".

import { api, type UnfinishedImport } from './api';
import { openFolder, openLibraryView } from './folderlink';
import { say, type MessageAction } from './messages';
import { errText } from './text';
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

/** The library: opens its tag window, quick sort or "Move to…" for these, or goes on with imports that were cut short. */
interface Host { tag: (ids: number[]) => void; sort: (ids: number[]) => void; move: (ids: number[]) => void; trash: (ids: number[]) => Promise<unknown>; goOn: (left: UnfinishedImport[]) => void }
let host: Host | null = null;
export function setArrivedHost(h: Host | null) {
  host = h;
}

export function showArrived(ids: number[]) {
  openLibraryView({ kind: 'arrived', lot: keepArrived(ids) });
}
/** Something the app just made: one is shown in its folder, several on a page of their own. */
export async function showMade(ids: number[]) {
  try {
    const [one, ...more] = await api.itemsByIds(ids);
    if (!one) say('It isn’t there any more.');
    else if (more.length) showArrived(ids);
    else openFolder(one.folderId, one.id);
  } catch (e) {
    say(errText(e), 'problem');
  }
}
export function tagArrived(ids: number[]) {
  host?.tag(ids);
}
export function moveArrived(ids: number[]) {
  host?.move(ids);
}
/** To the trash, with Ctrl+Z. */
export const trashArrived = async (ids: number[]) => void (await host?.trash(ids));
/** (Shown in the library: its password window, its messages.) */
export function goOnImport(left: UnfinishedImport[]) {
  openLibraryView(null);
  host?.goOn(left);
}
/** (Quick sort takes the whole window: out of the viewer or the settings first.) */
export function sortArrived(ids: number[]) {
  openLibraryView(null);
  host?.sort(ids);
}

/** "Show" on a message about things just made (nothing made: no button). */
export const showAction = (ids: number[]): MessageAction | undefined => (ids.length ? { label: 'Show', run: () => void showMade(ids) } : undefined);

onVaultClosed(() => lots.clear());
