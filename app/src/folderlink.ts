// Opening a folder in the library from anywhere (a message's "Open folder"
// button, for example). App says how to get there.

let opener: ((id: number | null, item?: number) => void) | null = null;

/** App: how to show a folder (null: the top level), with an item brought into view if given. */
export function setFolderOpener(f: typeof opener) {
  opener = f;
}

/** Show this folder in the library, whatever is on the screen now. */
export function openFolder(id: number | null, item?: number) {
  opener?.(id, item);
}
