// "3 couldn't be read · Show": the items a face scan couldn't open, by name,
// with a way to try them again.

import { useEffect, useState } from 'react';
import { api, thumbUrl, type Item } from '../api';
import { openUnreadable, type UnreadableScope } from '../facesort';
import { askFaceScan } from '../ml/facescan';
import { errText } from '../text';
import { plural } from '../undo';
import { Modal } from './Dialogs';
import './people.css';

/** At most this many are listed (all of them are tried again). */
const SHOWN = 120;

export function FaceUnreadableDialog({ scope }: { scope: UnreadableScope }) {
  const [ids, setIds] = useState<number[] | null>(null);
  const [items, setItems] = useState<Item[]>([]);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const close = () => openUnreadable(null);
  useEffect(() => {
    let live = true;
    void (async () => {
      try {
        const only = scope.ids && new Set(scope.ids);
        const all = (await api.facesUnreadable(scope.folder)).filter((id) => !only || only.has(id));
        if (!live) return;
        setIds(all);
        const list = await Promise.all(all.slice(0, SHOWN).map((id) => api.getItem(id).catch(() => null)));
        if (live) setItems(list.filter((i): i is Item => !!i));
      } catch (e) {
        if (live) setErr(errText(e));
      }
    })();
    return () => {
      live = false;
    };
  }, [scope]);
  const again = async () => {
    if (!ids?.length) return;
    setBusy(true);
    try {
      await askFaceScan({ ids }, plural(ids.length, 'item'));
      close();
    } catch (e) {
      setErr(errText(e));
      setBusy(false);
    }
  };
  return (
    <Modal title={`Couldn't be read for faces · ${scope.label}`} onClose={close} wide>
      {ids === null && !err && <span className="faint">Looking…</span>}
      {ids?.length === 0 && <p className="muted" style={{ margin: 0 }}>Nothing here: every scanned item could be read.</p>}
      {!!ids?.length && (
        <>
          <p className="muted" style={{ margin: 0, fontSize: 13 }}>
            {plural(ids.length, "item couldn't", "items couldn't")} be opened to look for faces. The file may be damaged, or of a kind this PC can't show.
            They are left as they are, and the scan doesn't wait for them.
          </p>
          <ul className="unread-list">
            {items.map((i) => (
              <li key={i.id}>
                <img src={thumbUrl(i.id)} alt="" loading="lazy" draggable={false} onError={(e) => { e.currentTarget.style.visibility = 'hidden'; }} />
                <span className="ellipsis" title={i.name}>{i.name}</span>
              </li>
            ))}
          </ul>
          {ids.length > items.length && items.length > 0 && <span className="faint" style={{ fontSize: 12 }}>and {(ids.length - items.length).toLocaleString()} more</span>}
        </>
      )}
      {err && <div className="error" role="alert">{err}</div>}
      <div className="row" style={{ justifyContent: 'flex-end' }}>
        <button type="button" className="btn" onClick={close}>Close</button>
        {!!ids?.length && <button type="button" className="btn btn-primary" disabled={busy} onClick={again}>Try {ids.length === 1 ? 'it' : 'them'} again</button>}
      </div>
    </Modal>
  );
}
