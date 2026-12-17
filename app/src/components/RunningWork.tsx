// "Close while this is running?" and "Lock while this is running?": what you
// started that still runs, how far it is, and what becomes of it (keepopen.ts).
// Never shown for the panic key, the auto-lock or Windows shutting down.

import { useEffect, useState } from 'react';
import { api, onEvent } from '../api';
import { countText, useJobs } from '../jobs';
import { longJobs, type LongJob } from '../keepopen';
import { lockVault } from '../locking';
import { Modal } from './Dialogs';

/** One row per job. The ones that ended since the question came up stay, as "Finished". */
function WorkList({ seen }: { seen: LongJob[] }) {
  const now = longJobs();
  return (
    <div className="running-work">
      {seen.map((w) => {
        const j = now.find((x) => x.id === w.id);
        return (
          <div key={w.id} className="running-work-row">
            <span className="row-between"><b>{w.label}</b><span className="faint mono">{j ? countText(j.job) : 'Finished'}</span></span>
            {j && <span className="muted">{w.after}</span>}
          </div>
        );
      })}
    </div>
  );
}

/** `what`: closing the window or locking the vault. */
export function RunningWorkDialog({ what, onStay, onGo }: { what: 'close' | 'lock'; onStay: () => void; onGo: () => void }) {
  useJobs(); // (the counts go on while the question waits)
  const [seen, setSeen] = useState(longJobs);
  const fresh = longJobs().filter((w) => !seen.some((x) => x.id === w.id));
  useEffect(() => {
    if (fresh.length) setSeen((s) => [...s, ...fresh]);
  }, [fresh.length]); // eslint-disable-line react-hooks/exhaustive-deps
  const left = longJobs().length > 0;
  const verb = what === 'close' ? 'Close' : 'Lock';
  return (
    <Modal title={left ? `${verb} while this is running?` : 'Everything is finished now'} onClose={onStay}>
      <WorkList seen={seen} />
      <div className="row" style={{ justifyContent: 'flex-end' }}>
        <button type="button" className={`btn${left ? ' btn-danger-solid' : ''}`} onClick={onGo}>{left ? `${verb} anyway` : verb}</button>
        <button type="button" className="btn btn-primary" data-autofocus onClick={onStay}>{left ? 'Keep it running' : 'Stay'}</button>
      </div>
    </Modal>
  );
}

/** Once, in App: the question when the window is closed while something runs (closing.rs asks for it). */
export function CloseWhileRunning({ open }: { open: boolean }) {
  const [asking, setAsking] = useState(false);
  useEffect(() => {
    const off = onEvent('close-work-asks', () => {
      setAsking(true);
      // (Until this arrives, closing again closes: the window may not work.)
      api.closeWorkAnswer('shown').catch(() => {});
    });
    return () => void off.then((u) => u());
  }, []);
  // Locked meanwhile (the panic key, the auto-lock): there is nothing left to ask.
  useEffect(() => {
    if (!open) setAsking(false);
  }, [open]);
  if (!open || !asking) return null;
  return (
    <RunningWorkDialog what="close" onGo={() => api.closeWorkAnswer('stop').catch(() => {})} onStay={() => {
      setAsking(false);
      api.closeWorkAnswer('stay').catch(() => {});
    }} />
  );
}

/** The Lock button while something runs. */
export function LockWhileRunning({ onClose }: { onClose: () => void }) {
  return <RunningWorkDialog what="lock" onStay={onClose} onGo={() => {
    onClose();
    lockVault().catch(() => {});
  }} />;
}
