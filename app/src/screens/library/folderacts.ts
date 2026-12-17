// What the sidebar's folder rows and the folder cards can do, as one object that
// never changes: the rows are memoised and draw again only when their own folder
// (or whether it is open, selected, cut or folded) changes, not on every click or
// rubber-band step. With very many folders that was most of the time a click took.

import { useMemo } from 'react';
import type { FolderCard } from '../../api';
import type { MenuItem } from '../../components/Dialogs';
import { useEvent } from '../../useevent';

/** Which list a folder was clicked in (Shift + click selects along that list). */
export type FolderPlace = 'tree' | 'pinned' | 'cards';

export interface FolderActs {
  click: (e: React.MouseEvent, f: FolderCard, where: FolderPlace) => void;
  open: (f: FolderCard) => void;
  context: (e: React.MouseEvent, f: FolderCard) => void;
  drag: (e: React.PointerEvent, f: FolderCard) => void;
  /** Middle button: a new tab, with Shift a slideshow. */
  middle: (e: React.MouseEvent, f: FolderCard) => void;
  fold: (id: number) => void;
  menu: (f: FolderCard) => MenuItem[];
}

/** The same object every time, always doing what `now` says now. */
export function useFolderActs(now: FolderActs): FolderActs {
  const click = useEvent(now.click);
  const open = useEvent(now.open);
  const context = useEvent(now.context);
  const drag = useEvent(now.drag);
  const middle = useEvent(now.middle);
  const fold = useEvent(now.fold);
  const menu = useEvent(now.menu);
  return useMemo(() => ({ click, open, context, drag, middle, fold, menu }), [click, open, context, drag, middle, fold, menu]);
}

/** The middle mouse button on a folder (and no auto-scroll from it). */
export const middleButton = (f: FolderCard, acts: FolderActs) => ({
  onMouseDown: (e: React.MouseEvent) => {
    if (e.button === 1) e.preventDefault();
  },
  onAuxClick: (e: React.MouseEvent) => {
    if (e.button === 1) acts.middle(e, f);
  },
});
