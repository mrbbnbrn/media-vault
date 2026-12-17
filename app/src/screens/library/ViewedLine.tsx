// The line on top of Recently viewed: what counts as viewed, and forgetting it.

import { useState } from 'react';
import { ConfirmDialog } from '../../components/Dialogs';
import { count } from '../../text';
import { VIEWED_MOST, VIEWED_MS } from '../../viewed';

export function ViewedLine({ any, onForget }: {
  /** There is something to forget. */
  any: boolean;
  /** `everything`: also how often things were viewed, where videos were left off, and the last searches. */
  onForget: (everything: boolean) => Promise<void>;
}) {
  const [asking, setAsking] = useState(false);
  const [everything, setEverything] = useState(false);
  return (
    <div className="faint viewed-line">
      What the viewer showed for at least {VIEWED_MS / 1000} seconds, last one first (up to {count(VIEWED_MOST)}).{' '}
      {any && <button type="button" className="link" onClick={() => { setEverything(false); setAsking(true); }}>Clear this list…</button>}
      {asking && (
        <ConfirmDialog title="Clear Recently viewed?" confirm="Clear the list" onConfirm={() => onForget(everything)} onClose={() => setAsking(false)}>
          <p style={{ margin: 0 }}>Media Vault forgets when you last looked at things. The pictures and videos themselves stay where they are. Ctrl+Z brings the list back until the vault is locked.</p>
          <label className="viewed-all">
            <input type="checkbox" checked={everything} onChange={(e) => setEverything(e.target.checked)} />
            <span>Also forget how often things were viewed, where videos were left off (Continue watching) and your last searches</span>
          </label>
        </ConfirmDialog>
      )}
    </div>
  );
}
