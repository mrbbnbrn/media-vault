// Settings → About → Updates: "Install an update…" from a downloaded zip, and
// going back to the version before (update.ts, update.rs).

import { useEffect, useState } from 'react';
import { api, pickUpdateZip, type UpdateInfo, type UpdateStatus } from '../api';
import { longWork } from '../keepopen';
import { errText } from '../text';
import { formatBytes } from '../theme';
import { installUpdate, previousWords, stopUpdate, updateWords, useUpdate } from '../update';
import { ConfirmDialog } from './Dialogs';
import { WarnIcon } from './Icons';

export function UpdateSection() {
  const u = useUpdate();
  const [status, setStatus] = useState<UpdateStatus | null>(null);
  const [looking, setLooking] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  /** A zip that was looked into ("back": the version before), waiting for yes or no. */
  const [ask, setAsk] = useState<{ path: string; info: UpdateInfo } | 'back' | null>(null);
  useEffect(() => {
    api.updateStatus().then(setStatus).catch(() => {});
  }, []);
  const choose = async () => {
    setProblem(null);
    const path = await pickUpdateZip();
    if (!path) return;
    setLooking(true);
    try {
      setAsk({ path, info: await api.updateLook(path) });
    } catch (e) {
      setProblem(errText(e));
    } finally {
      setLooking(false);
    }
  };
  const before = status && previousWords(status);
  const busy = u.phase !== 'idle' || looking;
  const words = ask && ask !== 'back' ? updateWords(ask.info) : null;
  return (
    <section className="section">
      <h2>Updates</h2>
      <p className="muted" style={{ margin: 0, lineHeight: 1.6 }}>
        The app never looks for updates or downloads anything by itself. When you have downloaded a newer version, it can put
        it in place for you.
      </p>
      <div className="setting">
        <div className="text">
          <span className="title">Install an update</span>
          <span className="desc">
            Pick the zip as you downloaded it from the Media Vault releases: the app (MediaVault-app-windows.zip) or one of its
            packs (face recognition, 3D and other models, video tool, web engine). You see what is in it before anything
            happens. Your vaults and settings aren’t touched.
          </span>
        </div>
        <button type="button" className="btn btn-primary" disabled={busy} onClick={() => void choose()}>
          {looking ? 'Looking…' : 'Install an update…'}
        </button>
      </div>
      {u.phase === 'unpacking' && (
        <div className="setting" role="status">
          <div className="text">
            <span className="title">Unpacking{u.total ? ` · ${Math.floor((u.done / u.total) * 100)} %` : '…'}</span>
            <div className={u.total ? 'bar' : 'bar indef'}><div style={u.total ? { width: `${(u.done / u.total) * 100}%` } : undefined} /></div>
          </div>
          <button type="button" className="btn" onClick={stopUpdate}>Stop</button>
        </div>
      )}
      {u.phase === 'restarting' && <div className="info" role="status">Media Vault closes now and starts again by itself.</div>}
      {problem && <div className="error" role="alert">{problem}</div>}
      {before && (
        <div className="setting">
          <div className="text">
            <span className="title">{before.title}</span>
            <span className="desc">
              The version from before the last update is kept in the app’s folder as “MediaVault (previous).exe”; the two change
              places. If a new version ever doesn’t open, start that file instead.
            </span>
          </div>
          <button type="button" className="btn" disabled={busy} onClick={() => { setProblem(null); setAsk('back'); }}>{before.button}</button>
        </div>
      )}
      {words && ask && ask !== 'back' && (
        <ConfirmDialog title={words.title} confirm={words.button} danger={words.careful} onClose={() => setAsk(null)}
          onConfirm={() => void installUpdate(ask.path)}>
          <p style={{ marginTop: 0 }}>{words.lead}</p>
          {words.warn && <Warn text={words.warn} />}
          <What kept={ask.info.app} bytes={ask.info.bytes} />
        </ConfirmDialog>
      )}
      {ask === 'back' && before && (
        <ConfirmDialog title={`${before.title}?`} confirm="Change and restart" danger={!!before.warn} onClose={() => setAsk(null)}
          onConfirm={() => void installUpdate(null)}>
          {before.warn && <Warn text={before.warn} />}
          <What kept />
        </ConfirmDialog>
      )}
    </section>
  );
}

function Warn({ text }: { text: string }) {
  return <div className="notice" style={{ margin: '0 0 12px' }}><WarnIcon /><span>{text}</span></div>;
}

/** What will happen, and what would stop because of it. */
function What({ kept, bytes }: { kept: boolean; bytes?: number }) {
  const work = longWork();
  return (
    <>
      <p style={{ margin: 0 }}>
        Everything is saved and the vault is locked; then the app closes, changes the files{bytes ? ` (${formatBytes(bytes)})` : ''} and
        starts again.{kept ? ' This version is kept, so you can come back to it.' : ''} If anything goes wrong, everything stays as it is now.
      </p>
      {work.length > 0 && (
        <p style={{ marginBottom: 0 }}>
          <b>{work.join(', ')} {work.length === 1 ? 'is' : 'are'} still running and will stop.</b>
        </p>
      )}
    </>
  );
}
