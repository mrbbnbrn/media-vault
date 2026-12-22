// Safety tools: export decrypted copies, check for damage, login history.

import { infoKeptText } from '../infokept';
import { errText } from '../text';
import { inPlace } from '../words';
import { dismissShare } from '../tasks';
import { PROBLEM_MS, RESULT_MS, useAutoDismiss } from '../autodismiss';
import { useEffect, useState } from 'react';
import { api, onEvent, pickFolder, type CheckLeft, type DamageReport, type LastCheck, type ExportRequest, type LoginInfo } from '../api';
import { dismissCheck, dismissExport, startCheck, startExport, useTasks } from '../tasks';
import { formatBytes } from '../theme';
import { plural } from '../undo';
import { Modal } from './Dialogs';
import { ExportIcon, ShieldIcon, WarnIcon } from './Icons';
import { MadeButton } from './MadeButton';
import { RepairFromCopy } from './SecondCopy';
import { ShareTaskCards } from './ShareDialog';


/** Asks where to export, after a clear warning that the copies are not encrypted. */
export function ExportDialog(props: { request: Omit<ExportRequest, 'dest'>; what: string; onClose: () => void }) {
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const go = async () => {
    setErr(null);
    const dest = await pickFolder('Export decrypted copies to…');
    if (!dest) return;
    setBusy(true);
    try {
      await startExport({ ...props.request, dest });
      props.onClose();
    } catch (e) {
      setErr(errText(e));
      setBusy(false);
    }
  };
  return (
    <Modal title={`Export ${props.what}`} onClose={props.onClose}>
      <div className="notice row" style={{ gap: 10, alignItems: 'flex-start' }}>
        <WarnIcon size={18} />
        <span>
          The exported copies are <b>ordinary, unencrypted files</b>. Anyone who can open that folder can see them.
          Your vault itself stays as it is.
        </span>
      </div>
      <p className="muted" style={{ fontSize: 14, lineHeight: 1.6 }}>
        A new folder is made inside the folder you choose, with the original file names
        {props.request.ids?.length ? '' : ' and the same folders as in the vault'}. Items in the trash are not exported.
      </p>
      {err && <div className="error">{err}</div>}
      <div className="row" style={{ justifyContent: 'flex-end', gap: 8 }}>
        <button type="button" className="btn" onClick={props.onClose}>Cancel</button>
        <button type="button" className="btn btn-primary" disabled={busy} onClick={go}><ExportIcon /> Choose folder and export</button>
      </div>
    </Modal>
  );
}

export function DamageReportView(props: { report: DamageReport; onTrashed?: () => void }) {
  const r = props.report;
  const [moved, setMoved] = useState(false);
  const mended = r.repaired ?? 0;
  const live = r.damaged.filter((d) => !d.inTrash);
  return (
    <div className="damage">
      {r.byItself && (
        <p className="muted" style={{ margin: 0 }}>
          Found by the vault’s own check while you were away.
          {mended > 0 && ` ${plural(mended, 'damaged file')} ${mended === 1 ? 'was' : 'were'} put right from the second copy.`}
          {' '}If it happens again, have a look at the vault’s drive.
        </p>
      )}
      {r.cancelled && <p className="faint">Stopped early: only part of the vault was checked. The next check can go on from here.</p>}
      {r.drive && (
        <div className="error">
          The drive stopped answering, so the check ended early ({r.drive}). That is not damage to your files: check the cable or the drive,
          then let the check go on.
        </div>
      )}
      {r.damaged.length === 0 && r.backupsBad.length === 0 ? r.drive || r.byItself ? null : (
        <p className="row" style={{ gap: 8 }}><ShieldIcon size={18} /> <b>{r.cancelled ? 'No damage until then.' : 'Everything is fine.'}</b></p>
      ) : (
        <p className="row" style={{ gap: 8, color: 'var(--danger)' }}><WarnIcon size={18} /> <b>Some damage was found.</b></p>
      )}
      {!r.byItself && <p className="muted" style={{ fontSize: 13 }}>
        Checked {plural(r.itemsChecked, 'item')} ({formatBytes(r.bytesChecked)}) in {Math.max(1, Math.round(r.seconds))} s.
        {' '}{plural(r.backupsOk, 'library backup')} OK{r.backupsBad.length ? `, ${r.backupsBad.length} damaged` : ''}.
        {r.thumbsRedone > 0 && ` ${plural(r.thumbsRedone, 'damaged thumbnail')} will be made again.`}
        {r.madeRedone > 0 && ` ${plural(r.madeRedone, 'damaged preview or 3D file')} will be made again.`}
        {r.vaultFilesFixed > 0 && ' A damaged copy of the vault’s own files (key file or library) was found and written again.'}
      </p>}
      {r.damaged.length > 0 && (
        <>
          <div className="damage-list">
            {r.damaged.map((d) => (
              <div key={d.id} className="row-between">
                <span className="ellipsis"><b>{d.name}</b> <span className="faint">{inPlace(d.location)}{d.inTrash ? ' (in the trash)' : ''}</span></span>
                <span className="faint" style={{ fontSize: 12 }}>{d.problem}</span>
              </div>
            ))}
          </div>
          <p className="muted" style={{ fontSize: 13 }}>
            These can't be opened any more. If you still have the original files, import them again.
            A copy of the vault folder on another drive (a backup) would also have them.
          </p>
          <RepairFromCopy ids={r.damaged.map((d) => d.id)} />
          {live.length > 0 && (
            <button type="button" className="btn btn-sm" disabled={moved} onClick={async () => {
              await api.deleteItems(live.map((d) => d.id));
              setMoved(true);
              props.onTrashed?.();
            }}>{moved ? 'Moved to the trash' : `Move ${plural(live.length, 'damaged item')} to the trash`}</button>
          )}
        </>
      )}
      {r.backupsBad.length > 0 && (
        <p className="muted" style={{ fontSize: 13 }}>Damaged library backups: {r.backupsBad.join(', ')}. Fresh ones are made while you use the vault.</p>
      )}
    </div>
  );
}

/** Settings: when the vault was last checked, and how that ended. */
export function LastCheckLine() {
  const [last, setLast] = useState<LastCheck | null | undefined>(undefined);
  useEffect(() => {
    const load = () => void api.lastCheck().then(setLast).catch(() => {});
    load();
    const off = onEvent('check-done', load);
    return () => void off.then((u) => u());
  }, []);
  if (last === undefined) return null;
  return <p className="faint" style={{ margin: 0 }}>{lastCheckText(last)}</p>;
}

/** Settings: "Check now", or "Go on" when the last check didn't get to the end. */
export function CheckButtons() {
  const t = useTasks();
  const [left, setLeft] = useState<CheckLeft | null>(null);
  const running = !!t.check;
  useEffect(() => {
    if (!running) api.checkLeft().then(setLeft).catch(() => {});
  }, [running]);
  if (running) {
    return (
      <div>
        <button type="button" className="btn btn-primary" disabled>
          <ShieldIcon /> Checking… {t.check!.total ? `${t.check!.done.toLocaleString()} / ${t.check!.total.toLocaleString()}` : ''}
        </button>
        <button type="button" className="btn" style={{ marginLeft: 8 }} onClick={() => api.cancelTask('check')}>Stop</button>
      </div>
    );
  }
  return (
    <div>
      <button type="button" className="btn btn-primary" onClick={() => void startCheck(!!left)}>
        <ShieldIcon /> {left ? `Go on (${left.done.toLocaleString()} of ${left.total.toLocaleString()} done)` : 'Check now'}
      </button>
      {left && <button type="button" className="btn" style={{ marginLeft: 8 }} onClick={() => void startCheck()}>Start again</button>}
    </div>
  );
}

export function lastCheckText(last: LastCheck | null): string {
  if (!last) return 'This vault has not been checked yet.';
  const on = when(Math.round(last.at / 1000));
  if (!last.whole) return `Last check: ${on}, ended early because the drive stopped answering (${plural(last.items, 'item')} checked, ${last.damaged ? `${last.damaged} damaged` : 'no damage'} until then).`;
  return `Last check: ${on}, ${plural(last.items, 'item')}, ${last.damaged ? `${last.damaged} damaged` : 'no damage found'}.`;
}

/** Progress cards for the corner of the library (they close by themselves; hovering keeps them). */
export function TaskCards(props: { paused?: boolean }) {
  const t = useTasks();
  const [showReport, setShowReport] = useState(false);
  const damage = !!t.checkResult && 'report' in t.checkResult && t.checkResult.report.damaged.length > 0;
  // (What the vault found by itself stays until it is read.)
  const own = !!t.checkResult && 'report' in t.checkResult && !!t.checkResult.report.byItself;
  useAutoDismiss(t.checkResult, dismissCheck, damage ? PROBLEM_MS * 3 : RESULT_MS, !!props.paused || showReport || own);
  // (As long as a problem: there is a button to press.)
  useAutoDismiss(t.exportDone, dismissExport, PROBLEM_MS, !!props.paused);
  useAutoDismiss(t.shareDone, dismissShare, PROBLEM_MS, !!props.paused);
  return (
    <>
      {t.checkResult && (
        <div className="icard">
          <div className="row-between">
            <b>{'error' in t.checkResult ? 'Check stopped' : t.checkResult.report.damaged.length ? 'Damage found' : own ? 'Damage found and repaired' : t.checkResult.report.drive ? 'The drive stopped answering' : t.checkResult.report.cancelled ? 'Check stopped' : 'No damage found'}</b>
            <span className="row" style={{ gap: 10 }}>
              {'report' in t.checkResult && <button type="button" className="link" onClick={() => setShowReport(true)}>Details</button>}
              <button type="button" className="link" onClick={dismissCheck}>Dismiss</button>
            </span>
          </div>
          {'error' in t.checkResult && <span style={{ fontSize: 13 }}>{t.checkResult.error}</span>}
        </div>
      )}
      {t.exportDone && (
        <div className="icard">
          <div className="row-between">
            <b>{t.exportDone.error ? 'Export failed' : t.exportDone.cancelled ? 'Export stopped' : 'Export finished'}</b>
            <button type="button" className="link" onClick={dismissExport}>Dismiss</button>
          </div>
          <span style={{ fontSize: 13 }}>
            {t.exportDone.error ?? `${plural(t.exportDone.exported, 'file')} (${formatBytes(t.exportDone.bytes)}) written to ${t.exportDone.folder}`}
            {t.exportDone.failed.length > 0 && ` · ${t.exportDone.failed.length} couldn't be exported (${t.exportDone.failed.slice(0, 3).map((f) => f[0]).join(', ')}${t.exportDone.failed.length > 3 ? '…' : ''})`}
          </span>
          {infoKeptText(t.exportDone.infoKept) && <span className="muted" style={{ fontSize: 13 }}>{infoKeptText(t.exportDone.infoKept)}.</span>}
          {t.exportDone.exported > 0 && <div className="row" style={{ marginTop: 8 }}><MadeButton what="export" label="Open folder" /></div>}
        </div>
      )}
      {!t.shareWatched && <ShareTaskCards />}
      {showReport && t.checkResult && 'report' in t.checkResult && (
        <Modal title="Check for damage" wide onClose={() => setShowReport(false)}>
          <DamageReportView report={t.checkResult.report} />
        </Modal>
      )}
    </>
  );
}

export function hasTaskCards(t: ReturnType<typeof useTasks>) {
  // Progress shows in the background-jobs ring (ActivityRing); only results get a card.
  return !!(t.checkResult || t.exportDone || (!t.shareWatched && t.shareDone));
}

function when(sec: number) {
  return new Date(sec * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });
}

/** Shown once after unlocking: when the vault was last opened, and wrong passwords since. */
export function LoginBanner(props: { login: LoginInfo; onClose: () => void }) {
  const { last, failed } = props.login;
  if (!last && !failed.length) return null;
  const bad = failed.length > 0;
  return (
    <div className={`${bad ? 'notice' : 'info'} row-between`} role="status">
      <span>
        {last ? <>Last opened {when(last.at)} on <b>{last.computer}</b>.</> : 'First time this vault is opened here.'}
        {bad && (
          <> {' '}<b>{plural(failed.length, 'wrong password')}</b> {failed.length > 1 ? 'were' : 'was'} tried since then
            (latest {when(failed[failed.length - 1])}).</>
        )}
      </span>
      <button type="button" className="link" onClick={props.onClose}>Dismiss</button>
    </div>
  );
}
