// Undoing a delete or a move, when part of it can't go back any more: something was deleted
// for good since, or the folder it came from is gone. The rest goes back, and it is said.

import { api } from './api';
import { CantUndo, plural, UndoNote } from './undo';

/** Out of the trash again. */
export async function bringBack(items: number[], folders: number[] = []): Promise<UndoNote | undefined> {
  const f = folders.length ? await api.restoreFolders(folders) : 0;
  const i = items.length ? (await api.restoreItems(items)).there : 0;
  const lost = [folders.length - f, items.length - i];
  const n = lost[0] + lost[1];
  if (!n) return undefined;
  if (!f && !i) throw new CantUndo(`${n === 1 ? 'it was' : 'they were'} deleted for good.`);
  return new UndoNote(`${[lost[0] ? plural(lost[0], 'folder') : '', lost[1] ? plural(lost[1], 'item') : ''].filter(Boolean).join(' and ')} ${n === 1 ? 'was' : 'were'} deleted for good`);
}

/** Back to the folder each came from. `more`: other things go back with them (then it is worth doing even if none of these can). */
export async function moveHome(homes: ReadonlyMap<number | null, number[]>, more = false): Promise<UndoNote | undefined> {
  let went = 0;
  let stay = 0;
  for (const [folder, ids] of homes) {
    try {
      await api.moveItems(ids, folder);
      went += ids.length;
    } catch (e) {
      // Only a folder that is gone is passed over; anything else (the library is busy…) can be tried again.
      if (folder == null || (await api.folders()).some((f) => f.id === folder)) throw e;
      stay += ids.length;
    }
  }
  if (!stay) return undefined;
  const text = `${plural(stay, 'item')} ${stay === 1 ? 'stays where it is: its' : 'stay where they are: their'} old folder is gone`;
  if (!went && !more) throw new CantUndo(`${text}.`);
  return new UndoNote(text);
}
