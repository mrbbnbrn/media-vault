// The face scan's progress in one line, the same on the People page and in the
// Sort window (the ring shows it too): how far, how many faces, how long, or
// why it waits, with Pause / Carry on and Stop.

import { useEffect, useState } from 'react';
import { api } from '../api';
import { setBackgroundPaused } from '../bgpace';
import { refreshFaceScan, scanFolderName, setFaceScanPaused, setFaceScanWhen, stopFaceSearch, tryFacesAgain, useFaceScan } from '../ml/facescan';
import { scanLine, scanRow } from '../ml/scanprogress';
import { say } from '../messages';
import { errText } from '../text';
import { PauseIcon, PlayIcon } from './Icons';
import './people.css';

export function ScanLine() {
  const s = useFaceScan();
  const [trying, setTrying] = useState(false);
  useEffect(() => {
    void refreshFaceScan();
  }, []);
  if (!s || s.waiting <= 0) return null;
  const row = scanRow(s, scanFolderName);
  const tryAgain = async () => {
    setTrying(true);
    try {
      // (Runs both models once: that says what is wrong, or that they work again.)
      await api.facesEngineCheck();
    } catch (e) {
      say(`Face recognition can't start: ${errText(e)}`, 'problem');
    }
    await tryFacesAgain();
    setTrying(false);
  };
  return (
    <div className="scan-line" role="status">
      <span className="scan-text">{scanLine(s, scanFolderName)}</span>
      <span className="people-bar"><i style={{ width: `${Math.round((100 * row.done) / Math.max(1, row.total))}%` }} /></span>
      <span className="row" style={{ gap: 6 }}>
        {s.problem ? (
          <button type="button" className="btn btn-sm" disabled={trying} onClick={tryAgain}>{trying ? 'Trying…' : 'Try again'}</button>
        ) : s.hold === 'paused' || s.hold === 'pausedAll' ? (
          <button type="button" className="btn btn-sm btn-primary" title={s.hold === 'pausedAll' ? 'Resumes all background work' : undefined}
            onClick={() => (s.hold === 'paused' ? setFaceScanPaused(false) : setBackgroundPaused(false))}>
            <PlayIcon size={12} /> Carry on
          </button>
        ) : s.hold === 'away' ? (
          <button type="button" className="btn btn-sm" title="Scan also while you use the PC (Settings → Background work → When to scan)" onClick={() => setFaceScanWhen('always')}>
            <PlayIcon size={12} /> Scan now
          </button>
        ) : (
          <button type="button" className="btn btn-sm" title="Stays paused, also after a restart, until you carry on" onClick={() => setFaceScanPaused(true)}>
            <PauseIcon size={12} /> Pause
          </button>
        )}
        <button type="button" className="btn btn-sm ghost" title="Everything waiting leaves the line (faces already found stay). “Scan for faces” starts it again."
          onClick={() => void stopFaceSearch()}>Stop</button>
      </span>
    </div>
  );
}
