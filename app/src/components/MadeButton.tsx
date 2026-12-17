// "Open folder" / "Show the file" on the result of an export or a shared archive: shows in
// Explorer what was written last. (The backend knows where; no path goes there from here.)

import { api } from '../api';
import { say } from '../messages';
import { errText } from '../text';
import { FolderIcon } from './Icons';

export function MadeButton(props: { what: 'export' | 'share'; label: string; big?: boolean }) {
  return (
    <button type="button" className={props.big ? 'btn' : 'btn btn-sm'} onClick={() => { api.showMade(props.what).catch((e) => say(errText(e), 'problem')); }}>
      <FolderIcon size={14} /> {props.label}
    </button>
  );
}
