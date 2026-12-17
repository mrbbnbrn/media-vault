// What an empty page of the library says: why it is empty, and what would fill it.

import { ImportIcon, TrashIcon } from '../../components/Icons';
import { plural } from '../../undo';
import type { LibView } from '../Library';

/** The line in bold and the one under it, for a page with nothing on it. */
export function emptyText(view: LibView): [string, string] {
  const drag = 'Drag any files, folders or .7z archives from Windows onto any folder to import them.';
  switch (view.kind) {
    case 'trash': return ['The trash is empty', 'Deleted things wait here for 30 days before they go for good.'];
    case 'folder': return ['This folder is empty', 'Drag any files, folders or .7z archives from Windows here, or move things in from other folders.'];
    case 'search': return ['Nothing matches this search', 'Every tag, name and person in the search has to match. Take one away to find more.'];
    case 'favourites': return ['No favourites yet', 'Press F on a picture (or right-click it) to keep it here.'];
    case 'recent': return ['Nothing was added lately', 'What you import shows here for two weeks.'];
    case 'arrived': return ['Nothing left here', 'What an import or your phone just brought shows here, until it is deleted or the vault closes.'];
    case 'continue': return ['Nothing to continue', 'Videos you stopped part way show here.'];
    case 'timeline': return ['Nothing on this timeline yet', view.person != null ? 'Pictures and videos this person is found in show here, by date.' : drag];
    case 'similar': return ['Nothing similar found', 'Pictures are compared once they have been looked at in the background; try again later if you just imported.'];
    default: return ['Nothing here yet', drag];
  }
}

export function EmptyPage(props: {
  view: LibView;
  /** Things that are here but hidden by the type filter, and that type in words ("videos"). */
  hidden: number;
  word: string;
  onShowAll: () => void;
}) {
  const [title, text] = emptyText(props.view);
  const trash = props.view.kind === 'trash';
  return (
    <div className="dropzone">
      {trash ? <TrashIcon size={28} /> : <ImportIcon size={28} />}
      {props.hidden > 0 ? (
        <>
          <b>No {props.word} here</b>
          <span className="muted">Only {props.word} are shown on this page: {plural(props.hidden, 'other item')} {props.hidden === 1 ? 'is' : 'are'} hidden.</span>
          <button type="button" className="btn" onClick={props.onShowAll}>Show everything</button>
        </>
      ) : (
        <>
          <b>{title}</b>
          <span className="muted">{text}</span>
        </>
      )}
    </div>
  );
}
