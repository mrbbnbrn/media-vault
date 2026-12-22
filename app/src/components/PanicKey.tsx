// Settings → Security: the panic key, another combination for it, and whether
// it works while other programs are in front.

import { useEffect, useState } from 'react';
import type { PanicKeyState } from '../api';
import { comboOf, keyText, USUAL_PANIC_KEY, watchPanicKey, whyNot } from '../panickey';

export function PanicKeyRow({ value, onChange }: { value: string; onChange: (combo: string) => void }) {
  const [asking, setAsking] = useState(false);
  const [why, setWhy] = useState<string | null>(null);
  const [state, setState] = useState<PanicKeyState | null>(null);
  useEffect(() => watchPanicKey(setState), []);

  // While it asks, every key is for this row.
  useEffect(() => {
    if (!asking) return;
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopImmediatePropagation();
      if (e.key === 'Escape') return setAsking(false);
      if (['Control', 'Alt', 'AltGraph', 'Shift', 'Meta'].includes(e.key)) return;
      const combo = comboOf(e);
      const no = combo ? whyNot(combo) : 'Use a letter, a number or F1 to F11.';
      setWhy(no);
      if (combo && !no) {
        setAsking(false);
        onChange(combo);
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [asking, onChange]);

  const taken = state?.key === value && !state.everywhere;
  return (
    <div className="setting">
      <div className="text">
        <span className="title">Panic key</span>
        <span className="desc">Locks instantly and minimises the window, even mid-video. Works while the app is in the background.</span>
        {asking && <span className="desc" role="status">{why ?? 'Press the new keys together, like Ctrl + Shift + K. Esc keeps the old ones.'}</span>}
        {taken && !asking && (
          <span className="desc" role="status" style={{ color: 'var(--danger)' }}>
            Another program on this PC uses {keyText(value)}, so it only works while Media Vault is in front. Close that program or choose other keys.
          </span>
        )}
      </div>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
        <span className="kbd">{asking ? 'Press the keys…' : keyText(value)}</span>
        <button type="button" className="btn btn-sm" onClick={() => { setWhy(null); setAsking(!asking); }}>{asking ? 'Cancel' : 'Change'}</button>
        {!asking && value !== USUAL_PANIC_KEY && (
          <button type="button" className="btn btn-sm" title={`Back to ${keyText(USUAL_PANIC_KEY)}`} onClick={() => onChange(USUAL_PANIC_KEY)}>Reset</button>
        )}
      </div>
    </div>
  );
}
