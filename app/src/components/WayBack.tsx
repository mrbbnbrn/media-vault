// The way back after "Show in its folder" from the river or the museum: a small
// button at the bottom of the library for a minute, unless it's used or closed.

import { useEffect, useState } from 'react';
import { CloseIcon } from './Icons';

const STAYS_MS = 60_000;

export function WayBack(props: { label: string; onBack: () => void; onClose: () => void }) {
  const [over, setOver] = useState(false);
  useEffect(() => {
    if (over) return;
    const t = setTimeout(props.onClose, STAYS_MS);
    return () => clearTimeout(t);
  }, [over]); // eslint-disable-line react-hooks/exhaustive-deps
  return (
    <div className="way-back" role="status" onPointerEnter={() => setOver(true)} onPointerLeave={() => setOver(false)}>
      <button type="button" className="btn btn-sm btn-primary" onClick={props.onBack}>{props.label}</button>
      <button type="button" className="btn btn-icon btn-sm" aria-label="Close" title="Not now" onClick={props.onClose}><CloseIcon size={13} /></button>
    </div>
  );
}
