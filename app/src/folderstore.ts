// The folder list as the library last loaded it (names, covers, counts), for the
// places that only want names: the tabs, the viewer, the river, the face boxes.
// They used to ask the vault for the whole list again each time they opened.

import { api, type FolderCard } from './api';
import { onVaultClosed } from './vaultclosed';

let list: FolderCard[] | null = null;
const subs = new Set<(f: FolderCard[]) => void>();
onVaultClosed(() => {
  list = null;
});

/** The library loaded its folders (again). */
export function setFolderList(f: FolderCard[]) {
  if (f === list) return;
  list = f;
  subs.forEach((s) => s(f));
}

/** The folders as last loaded; asked for only when nothing is known yet. */
export function knownFolders(): Promise<FolderCard[]> {
  return list ? Promise.resolve(list) : api.folders();
}

/** Called with the list each time it is loaded. */
export function onFolderList(f: (folders: FolderCard[]) => void): () => void {
  subs.add(f);
  return () => subs.delete(f);
}
