// Settings: the folders left out of the river, Today's pick, Memories, Random
// journey and the slot machine (chosen in a folder's right-click menu), each
// with a way back.

import { useEffect, useState } from 'react';
import { api, type FolderCard } from '../api';
import { errText } from '../text';
import { say } from '../messages';
import { FolderIcon } from './Icons';

export const LEAVE_OUT = 'Leave out of the river, picks and memories';

export function LeftOutFolders() {
  const [list, setList] = useState<FolderCard[] | null>(null);
  const load = () => api.folders().then((f) => setList(f.filter((x) => x.leftOut === x.id))).catch(() => setList([]));
  useEffect(() => void load(), []);
  const back = (f: FolderCard) => {
    api.leaveOutFolders([f.id], false)
      .then(() => say(`“${f.name}” can come up again`, 'done'))
      .catch((e) => say(errText(e), 'problem'))
      .finally(load);
  };
  if (!list) return null;
  return (
    <div className="setting" id="left-out">
      <div className="text">
        <span className="title">Folders that never come up by themselves</span>
        <span className="desc">
          Their pictures and videos (subfolders too) stay out of the discovery river, Today’s pick, Memories, Random journey and the slot machine. In the folder itself, in searches and in
          anything you start from that folder they show as always. To add one, right-click a folder in the library and choose “{LEAVE_OUT}”.
        </span>
        {list.length ? (
          <ul className="left-out-list">
            {list.map((f) => (
              <li key={f.id}>
                <FolderIcon size={14} />
                <span className="ellipsis" title={[...f.path.map((c) => c.name), f.name].join(' › ')}>
                  {f.path.length > 0 && <span className="faint">{f.path.map((c) => c.name).join(' › ')} › </span>}{f.name}
                </span>
                <button type="button" className="btn btn-sm" onClick={() => back(f)}>Let it come up again</button>
              </li>
            ))}
          </ul>
        ) : <span className="desc">No folder is left out now.</span>}
      </div>
    </div>
  );
}
