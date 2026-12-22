// Settings → Security: were the 24 recovery words written down right? Typed
// here, they are only compared; nothing changes.

import { useState } from 'react';
import { api } from '../api';
import { countWords } from '../screens/Recover';
import { useHiddenFromCapture } from '../secretscreen';
import { errText } from '../text';
import { Busy, ErrorBox } from './Chrome';

export function CheckWords() {
  const [open, setOpen] = useState(false);
  const [right, setRight] = useState(false);
  return (
    <div className="section" style={{ maxWidth: 520 }}>
      <h2>Check my recovery words</h2>
      <p className="muted" style={{ margin: 0, lineHeight: 1.6 }}>
        Type the 24 words from your paper to see whether you wrote them down right. Nothing changes, and they aren’t kept.
      </p>
      {right && <div className="info" role="status">Right: these words open this vault. Put the paper back in its safe place.</div>}
      {open
        ? <WordsForm onRight={() => { setRight(true); setOpen(false); }} onClose={() => setOpen(false)} />
        : <div><button type="button" className="btn" onClick={() => { setRight(false); setOpen(true); }}>Check my words…</button></div>}
    </div>
  );
}

function WordsForm({ onRight, onClose }: { onRight: () => void; onClose: () => void }) {
  const [text, setText] = useState('');
  const [busy, setBusy] = useState(false);
  const [wrong, setWrong] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const n = countWords(text);
  useHiddenFromCapture();

  async function check(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      if (await api.checkRecovery(text)) return onRight();
      setWrong(true);
    } catch (err) {
      setError(errText(err));
    }
    setBusy(false);
  }

  return (
    <form className="field" onSubmit={check}>
      <label htmlFor="checkwords">Recovery words</label>
      <textarea id="checkwords" className="input" autoFocus spellCheck={false} autoComplete="off" value={text} readOnly={busy}
        onChange={(e) => { setText(e.target.value); setWrong(false); }} placeholder="1. word  2. word  3. word …" />
      <span className="faint mono" style={{ fontSize: 12, color: n > 24 ? 'var(--warn)' : undefined }}>{n} / 24 words</span>
      {wrong && (
        <div className="error" role="alert">
          Wrong: these words don’t open this vault. Compare each one with your paper, and their order. If the paper itself is wrong, make a new recovery key below.
        </div>
      )}
      <ErrorBox error={error} />
      <div className="row">
        <button type="submit" className="btn btn-primary" disabled={busy || n !== 24}>{busy ? <Busy label="Checking…" /> : 'Check'}</button>
        <button type="button" className="btn" disabled={busy} onClick={onClose}>Cancel</button>
      </div>
    </form>
  );
}
