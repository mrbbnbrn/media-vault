// Deleting folders that hold favourites or free copies: the question's text
// (components/FolderKeepDialog.tsx; the backend's foldertrash.rs does the work).

import type { FoldersProtected } from './apitypes';
import { plural } from './undo';
import { noSpaceCopies } from './words';

const list = (parts: string[]) => (parts.length <= 1 ? parts.join('') : `${parts.slice(0, -1).join(', ')} and ${parts[parts.length - 1]}`);

/** "This folder holds 4 favourites and 2 copies that take no space." (several folders: "These folders hold …"). */
export function protectedText(p: FoldersProtected, folders: number): string {
  const parts = [
    p.favourites ? plural(p.favourites, 'favourite') : '',
    p.copies ? noSpaceCopies(p.copies) : '',
    p.originals ? plural(p.originals, 'original with a copy that takes no space', 'originals with copies that take no space') : '',
  ].filter(Boolean);
  return `${folders === 1 ? 'This folder holds' : 'These folders hold'} ${list(parts)}.`;
}

/** What "Keep them" did, for the note (and the undo list). */
export function keptText(r: { items: number; folders: number; kept: number }): string {
  const went = [plural(r.items, 'item'), r.folders ? plural(r.folders, 'subfolder') : ''].filter(Boolean);
  return `Moved ${list(went)} to the trash · kept ${plural(r.kept, 'favourite or copy that takes no space', 'favourites and copies that take no space')}`;
}
