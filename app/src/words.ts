// The words for things that have one name everywhere in the window (menus, messages, help texts).
// What is saved keeps its own names (free_copy, weight, 'weighted', repeat 'one'…): only what you read is here.

import type { Repeat } from './playlist';
import { plural } from './undo';

/** Where things are that aren't in any folder. */
export const NO_FOLDER = 'Not in a folder';

/** For "Moved 3 items …": "to “Beach”", "out of their folder". */
export const toFolder = (name: string | null, n = 1) => (name == null ? `out of ${n === 1 ? 'its' : 'their'} folder` : `to “${name}”`);
/** For "Made 2 copies …": "in “Beach”", "outside the folders". */
export const inFolderName = (name: string | null) => (name == null ? 'outside the folders' : `in “${name}”`);
/** A place as the backend names it ("Trips › Rome"), in a sentence: "in Trips › Rome", "not in a folder". */
export const inPlace = (place: string) => (place === NO_FOLDER ? 'not in a folder' : `in ${place}`);

/** Copies that share the original's stored file. */
export const noSpaceCopies = (n: number) => plural(n, 'copy that takes no space', 'copies that take no space');

/** The repeat button; `kind`: what is on screen. */
export function repeatName(r: Repeat, kind?: string): string {
  if (r !== 'one') return r === 'all' ? 'Repeat all' : 'Repeat off';
  return kind === 'video' ? 'Play this video again and again' : kind === 'gif' ? 'Play this GIF again and again'
    : kind === 'audio' ? 'Play this again and again' : 'Stay on this picture';
}
