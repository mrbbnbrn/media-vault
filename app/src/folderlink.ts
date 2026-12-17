// Opening a folder in the library from anywhere (a message's "Open folder"
// button, for example). App says how to get there.

import type { LibView } from './screens/Library';

let opener: ((id: number | null, item?: number) => void) | null = null;

/** App: how to show a folder (null: the top level), with an item brought into view if given. */
export function setFolderOpener(f: typeof opener) {
  opener = f;
}

let viewer: ((v: LibView | null) => void) | null = null;
/** App: how to show any page of the library. */
export function setViewOpener(f: typeof viewer) {
  viewer = f;
}
/** Show this page of the library (Statistics, Look-alikes…; null: the one it is on), whatever is on the screen now. */
export function openLibraryView(v: LibView | null) {
  viewer?.(v);
}

/** Show this folder in the library, whatever is on the screen now. */
export function openFolder(id: number | null, item?: number) {
  opener?.(id, item);
}
