// Settings → Faces: the faces pack (face recognition only runs with it),
// where it runs, and the one-time rescan when the pack arrives.

import { useEffect, useState } from 'react';
import { api, type FaceEngineCheck, type FaceEngineStatus, type ScanStatus } from '../api';
import { NO_FACE_PACK, tryFacesAgain } from '../ml/facescan';
import { errText } from '../text';
import { ScanLine } from './ScanLine';
import './people.css';

export { NO_FACE_PACK };

/** What "Test" found, in words. */
export function checkText(c: FaceEngineCheck): string {
  const ms = (x: number) => `${Math.max(1, Math.round(x)).toLocaleString()} ms`;
  const card = c.gpuMs != null ? `${ms(c.gpuMs)} on the graphics card`
    : c.gpuRunError ? `the graphics card refused it (${c.gpuRunError})`
      : c.gpuLoadError ? `the graphics card can't load the models (${c.gpuLoadError})` : 'no graphics card that can be used';
  return `A picture with three faces: ${ms(c.cpuMs)} on the processor, ${card}.`;
}

export function FaceSection() {
  const [faces, setFaces] = useState<ScanStatus | null>(null);
  const [engine, setEngine] = useState<FaceEngineStatus | null>(null);
  const [checking, setChecking] = useState(false);
  const load = () => {
    api.facesStatus().then(setFaces).catch(() => {});
    api.facesEngine().then(setEngine).catch(() => {});
  };
  useEffect(load, []);
  const again = async () => {
    setChecking(true);
    await tryFacesAgain();
    load();
    setChecking(false);
  };
  const [tested, setTested] = useState<FaceEngineCheck | string | null>(null);
  const test = async () => {
    setChecking(true);
    setTested(null);
    try {
      setTested(await api.facesEngineCheck());
    } catch (e) {
      setTested(errText(e));
    }
    load();
    setChecking(false);
  };
  const native = engine?.native;
  const runsOn = native?.available ? (native.device === 'gpu' ? 'graphics card' : 'processor') : null;
  const total = engine ? engine.upgraded + engine.upgradeLeft : 0;
  return (
    <section className="section face-engine">
      <h2>Face recognition</h2>
      <p className="muted" style={{ margin: 0, lineHeight: 1.6 }}>
        Scan your pictures and the people in them are grouped in <b>People</b>: name someone once and every photo of them is
        named. Faces that are clearly them are named automatically (easy to undo); only unsure ones are asked. Files are never
        moved unless you say so. Everything stays on this PC, inside the encrypted vault.
      </p>
      {engine && (
        <div className="stats face-stats">
          <div className="stat"><span className="faint" style={{ fontSize: 12 }}>Face model</span><b>{native?.available ? 'InsightFace buffalo_l' : 'Not installed'}</b></div>
          {runsOn && <div className="stat"><span className="faint" style={{ fontSize: 12 }}>Runs on</span><b>{runsOn}</b></div>}
          {faces && <div className="stat"><span className="faint" style={{ fontSize: 12 }}>Scanned</span><b>{faces.scanned.toLocaleString()}</b></div>}
          {faces && <div className="stat"><span className="faint" style={{ fontSize: 12 }}>Faces found</span><b>{faces.faces.toLocaleString()}</b></div>}
          {faces && <div className="stat"><span className="faint" style={{ fontSize: 12 }}>Waiting</span><b>{faces.queued.toLocaleString()}</b></div>}
        </div>
      )}
      <ScanLine />
      {engine && engine.upgradeLeft > 0 && (
        <div className="info people-upgrade">
          <span>Scanning again with the new model: {engine.upgraded.toLocaleString()} of {total.toLocaleString()}. Your answers are kept.</span>
          <span className="people-bar"><i style={{ width: `${Math.round((100 * engine.upgraded) / Math.max(1, total))}%` }} /></span>
        </div>
      )}
      {native && (native.available ? (
        <div className="info row-between" style={{ gap: 12 }}>
          <span>
          Faces pack found{native.sharedRuntime ? ' (using ONNX Runtime from another download)' : ''}. InsightFace buffalo_l is for
          personal use only (its licence doesn't allow commercial use).
          {native.cardProblem && <><br />The graphics card couldn't take the face models ({native.cardProblem}), so the processor does it. The card is tried again by itself.</>}
          {tested && <><br />{typeof tested === 'string' ? `The test failed: ${tested}` : checkText(tested)}</>}
          </span>
          <button type="button" className="btn btn-sm" disabled={checking} title="Runs both face models on a made-up picture with three faces, on the processor and on the graphics card (a few seconds)" onClick={test}>
            {checking ? 'Testing…' : 'Test'}
          </button>
        </div>
      ) : (
        <div className="notice row-between" style={{ gap: 12 }}>
          <span>{native.problem && native.problem !== "The face recognition pack isn't installed." ? `${native.problem} ` : ''}{NO_FACE_PACK}</span>
          <button type="button" className="btn btn-sm" disabled={checking} onClick={again}>{checking ? 'Checking…' : 'Check again'}</button>
        </div>
      ))}
    </section>
  );
}
