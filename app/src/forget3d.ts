// When the 3D data kept in memory (depth maps, outlines, layers, borders, the
// pictures' pixels) must go: the vault was locked, or an item's stored file was
// replaced (a saved rotation, or its undo). After a replacement the same address
// shows another picture, so a map made from the old one must neither be used nor
// saved (it would be saved for the new file and stay wrong for good).

import { onLocked } from './api';
import { onItemsChanged } from './media';

const subs = new Set<(replaced: boolean) => void>();
let epoch = 0;

/** Called when everything made from the pictures must be forgotten (`replaced`: a file was replaced, the vault is still open). */
export function onForget3d(cb: (replaced: boolean) => void): () => void {
  subs.add(cb);
  return () => subs.delete(cb);
}

/**
 * Goes up with every "forget": work that reads it before and finds another number
 * after was made from a picture that may have changed meanwhile, so it isn't saved.
 */
export function forgetEpoch(): number {
  return epoch;
}

function forget(replaced: boolean) {
  epoch += 1;
  subs.forEach((f) => f(replaced));
}

onItemsChanged((replaced) => {
  if (replaced) forget(true);
});
void onLocked(() => forget(false)).catch(() => {});
