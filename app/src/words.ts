// The words for things that have one name everywhere in the window (menus, messages, help texts).

/** Where things are that aren't in any folder. */
export const NO_FOLDER = 'Not in a folder';

/** For "Moved 3 items …": "to “Beach”", "out of their folder". */
export const toFolder = (name: string | null, n = 1) => (name == null ? `out of ${n === 1 ? 'its' : 'their'} folder` : `to “${name}”`);
/** For "Made 2 copies …": "in “Beach”", "outside the folders". */
export const inFolderName = (name: string | null) => (name == null ? 'outside the folders' : `in “${name}”`);
