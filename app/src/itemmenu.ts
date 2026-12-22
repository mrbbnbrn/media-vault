// The library's item menu, for places outside it (the viewer's right-click menu):
// the same actions, worked out by the library (Library.tsx mediaActions), so a
// picture can be tagged, moved or shared the same way wherever it shows.

import type { MenuItem } from './components/Dialogs';
import { api } from './api';
import { bringBack } from './back';
import { noteItemsChanged } from './media';
import { pushUndo } from './undo';

type Provider = (id: number, leaveOut: string[]) => Promise<MenuItem[]>;
let provider: Provider | null = null;

/** Set by the library while it is open (null when it closes). */
export function setItemMenuProvider(p: Provider | null) {
  provider = p;
}

/** The library's actions for this item, minus the ones named in `leaveOut` (action ids). */
export function libraryItemMenu(id: number, leaveOut: string[] = []): Promise<MenuItem[]> {
  return provider ? provider(id, leaveOut).catch(() => []) : Promise.resolve([]);
}

/** `going` is called as soon as it is sure that it goes (nothing to ask, or asked and answered), before it has gone. */
type Trasher = (id: number, going: () => void) => Promise<boolean>;
let trasher: Trasher | null = null;

/** Set by the library: move one item to the trash (true when it went; false when you chose not to; throws when it failed). */
export function setItemTrasher(t: Trasher | null) {
  trasher = t;
}

/**
 * The viewer's Delete key: the library does it, the same way as its own Delete (undoable).
 * Where no library is there (multi-screen), it is done here; an original with free copies
 * needs the library's question first, so it stays and the reason is thrown.
 */
export async function trashFromViewer(id: number, going: () => void = () => {}): Promise<boolean> {
  if (trasher) return trasher(id, going);
  const copies = await api.freeCopiesOf([id]);
  if (copies.some(([, list]) => list.length > 0)) throw new Error('it has copies that take no space. Delete it in the library, which asks what to do with them.');
  going();
  await api.deleteItems([id]);
  noteItemsChanged();
  pushUndo('Moved 1 item to the trash', async () => {
    await bringBack([id]);
    noteItemsChanged();
  }, async () => {
    await api.deleteItems([id]);
    noteItemsChanged();
  });
  return true;
}
