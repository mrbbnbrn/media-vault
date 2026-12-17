// What the players do to the library, the same way everywhere, so no step is
// forgotten. After saving something made from an item (a frame, a cut-out, a
// GIF, an upscaled picture, an edited copy) next to it: the folder shows it when
// the viewer closes, its thumbnail is made, and Ctrl+Z takes it away again.

import { api } from './api';
import { howOften } from './howoften';
import { kickThumbnails, noteItemsChanged, type PlayItem } from './media';
import { pushUndo } from './undo';

/**
 * `what` for the undo: "“Beach (frame).jpg”", "5 frames from “Beach.mp4”". `ids`: the new
 * items only (one that was already there and is used again is not taken away by an undo).
 */
export function savedNextTo(ids: number[], what: string) {
  noteItemsChanged();
  kickThumbnails();
  if (!ids.length) return;
  pushUndo(`Saved ${what}`, async () => {
    await api.deleteItems(ids);
    noteItemsChanged();
  }, async () => {
    await api.restoreItems(ids);
    noteItemsChanged();
  });
}

// Favourite and weight from a player (the viewer, multi-screen): saved, undoable with Ctrl+Z
// (here and in the library), and the library shows them when the viewer closes.

export async function favouriteWithUndo(it: PlayItem, on: boolean): Promise<void> {
  if (it.itemId == null) return;
  const id = it.itemId;
  const set = async (to: boolean) => {
    await api.setFavourite([id], to);
    noteItemsChanged();
  };
  await set(on);
  pushUndo(on ? `Added “${it.name}” to favourites` : `Removed “${it.name}” from favourites`, () => set(!on), () => set(on));
}

/** The note of an item was changed from `was` (null: none) to `note`: Ctrl+Z puts the old one back. */
export function noteChanged(id: number, name: string, was: string | null, note: string | null) {
  const set = async (to: string | null) => {
    await api.setNote(false, id, to);
    noteItemsChanged();
  };
  noteItemsChanged();
  pushUndo(note ? `Saved the note on “${name}”` : `Removed the note on “${name}”`, () => set(was), () => set(note));
}

export async function weightWithUndo(it: PlayItem, weight: number, was: number): Promise<void> {
  if (it.itemId == null) return;
  const id = it.itemId;
  const set = async (to: number) => {
    await api.setWeight([id], to);
    noteItemsChanged();
  };
  await set(weight);
  pushUndo(`“${it.name}” comes up ${howOften(weight)}`, () => set(was), () => set(weight));
}
