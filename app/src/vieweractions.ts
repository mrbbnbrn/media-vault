// After saving something made from an item (a frame, a cut-out, a GIF, an
// upscaled picture, an edited copy) next to it: the same steps everywhere, so
// none is forgotten — the folder shows it when the viewer closes, its
// thumbnail is made, and Ctrl+Z takes it away again.

import { api } from './api';
import { kickThumbnails, noteItemsChanged } from './media';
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
  });
}
