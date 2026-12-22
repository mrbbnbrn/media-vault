// What an empty page of the library says: why it is empty, and what would fill it.

import { ImportIcon, TrashIcon } from '../../components/Icons';
import { plural } from '../../undo';
import { chipsOf, onlyKindWord } from '../../filter';
import type { LibView } from '../Library';

/** The line in bold and the one under it, for a page with nothing on it. */
export function emptyText(view: LibView): [string, string] {
  const drag = 'Drag any files, folders or archives (.7z, .zip) from Windows onto any folder to import them.';
  switch (view.kind) {
    case 'trash': return ['The trash is empty', 'Deleted things wait here for 30 days before they go for good.'];
    case 'folder': return ['This folder is empty', 'Drag any files, folders or archives (.7z, .zip) from Windows here, or move things in from other folders.'];
    case 'search': return ['Nothing matches this search', 'Every tag, name and person in the search has to match. Take one away to find more.'];
    case 'favourites': return ['No favourites yet', 'Press F on a picture (or right-click it) to keep it here.'];
    case 'recent': return ['Nothing was added lately', 'What you import shows here for two weeks.'];
    case 'viewed': return ['Nothing viewed yet', 'Pictures and videos the viewer showed for at least 2 seconds are listed here, last one first.'];
    case 'arrived': return ['Nothing left here', 'What an import or your phone just brought shows here, until it is deleted or the vault closes.'];
    case 'continue': return ['Nothing to continue', 'Videos you stopped part way show here.'];
    case 'timeline': return ['Nothing on this timeline yet', view.person != null ? 'Pictures and videos this person is found in show here, by date.' : drag];
    case 'similar': return ['Nothing similar found', 'Pictures are compared once they have been looked at in the background; try again later if you just imported.'];
    default: return ['Nothing here yet', drag];
  }
}

export function EmptyPage(props: {
  view: LibView;
  /** How many things the Filter button's choices hide here (null: couldn't be counted). */
  hidden: number | null;
  onShowAll: () => void;
  /** A search inside one folder: the same search everywhere. */
  onEverywhere?: () => void;
}) {
  const [title, text] = emptyText(props.view);
  const trash = props.view.kind === 'trash';
  const word = onlyKindWord(props.view.filter);
  return (
    <div className="dropzone">
      {trash ? <TrashIcon size={28} /> : <ImportIcon size={28} />}
      {props.view.filter && props.hidden !== 0 ? (
        <>
          <b>{word ? `No ${word} here` : 'Nothing here matches the filter'}</b>
          <span className="muted">Only these are shown on this page: {chipsOf(props.view.filter).map((c) => c.label).join(' + ')}.{props.hidden != null && ` ${plural(props.hidden, 'other item')} ${props.hidden === 1 ? 'is' : 'are'} hidden.`}</span>
          <button type="button" className="btn" onClick={props.onShowAll}>Show everything</button>
        </>
      ) : (
        <>
          <b>{title}</b>
          <span className="muted">{text}</span>
          {props.onEverywhere && <button type="button" className="btn" onClick={props.onEverywhere}>Search everywhere</button>}
        </>
      )}
    </div>
  );
}
