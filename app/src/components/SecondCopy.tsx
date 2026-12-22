// Settings > Second copy: a whole copy of the vault on another drive. Also
// the start screen's panel for such a copy, and "Repair" beside a damage report.

import { useEffect, useState } from 'react';
import { api, onEvent, pickFolder, type SecondCopy, type SecondMissing, type SecondOffer, type SecondRunning, type SecondStatus, type SecondWhen, type VaultEntry } from '../api';
import { say } from '../messages';
import { ago, headline, roughTime, runningText } from '../secondcopy';
import { errText } from '../text';
import { formatBytes } from '../theme';
import { plural } from '../undo';
import { Busy, ErrorBox } from './Chrome';
import { ConfirmDialog } from './Dialogs';
import { ShieldIcon, WarnIcon } from './Icons';

/** How the second copy is, kept up to date while its jobs run. */
function useSecond(): { status: SecondStatus | null; reload: () => Promise<void> } {
  const [status, setStatus] = useState<SecondStatus | null>(null);
  const reload = () => api.secondStatus().then(setStatus, () => {});
  useEffect(() => {
    void reload();
    const offs = [
      onEvent<SecondRunning>('second-progress', (running) => setStatus((s) => s && { ...s, running })),
      onEvent('second-done', () => void reload()),
    ];
    return () => offs.forEach((o) => void o.then((u) => u()));
  }, []);
  return { status, reload };
}

const WHEN: [SecondWhen, string][] = [
  ['day', 'Once a day'], ['week', 'Once a week'], ['unlock', 'After each unlock'], ['off', 'Only when I press Update now'],
];
const REMIND: [number, string][] = [[0, 'Never'], [7, 'After a week'], [14, 'After 2 weeks'], [30, 'After a month'], [90, 'After 3 months']];

export function SecondCopySection() {
  const { status, reload } = useSecond();
  const [error, setError] = useState<string | null>(null);
  const [offer, setOffer] = useState<{ folder: string; o: SecondOffer } | null>(null);
  const [looking, setLooking] = useState(false);
  const [giveUp, setGiveUp] = useState(false);

  const run = async (f: () => Promise<unknown>) => {
    setError(null);
    try {
      await f();
      await reload();
    } catch (e) {
      setError(errText(e));
    }
  };
  const choose = async () => {
    setError(null);
    const folder = await pickFolder('Where should the second copy go? (Best on another drive.)');
    if (!folder) return;
    setLooking(true);
    try {
      setOffer({ folder, o: await api.secondLook(folder) });
    } catch (e) {
      setError(errText(e));
    } finally {
      setLooking(false);
    }
  };
  const choosing = (
    <>
      {looking && <p className="muted" style={{ margin: 0 }}><Busy label="Looking at that drive…" /></p>}
      {offer && !looking && (
        <OfferCard offer={offer.o} onOther={() => void choose()}
          onYes={() => void run(async () => {
            await api.secondSet(offer.folder);
            setOffer(null);
          })} />
      )}
    </>
  );

  const copy = status?.copy;
  return (
    <section className="section">
      <h2>Second copy</h2>
      <p className="muted" style={{ margin: 0, lineHeight: 1.6 }}>
        A whole copy of this vault in a folder you choose on another drive. It is encrypted exactly like the vault and opens with
        the same password. If the vault’s drive fails you still have everything, and damaged files can be repaired from it.
      </p>
      <ErrorBox error={error} />
      {!status ? null : !copy ? (
        status.notPossible ? <div className="info">{status.notPossible}</div> : (
          <>
            {choosing}
            {!offer && !looking && (
              <div><button type="button" className="btn btn-primary" onClick={() => void choose()}>Choose a folder…</button></div>
            )}
          </>
        )
      ) : (
        <>
          {status.notPossible && <div className="info">{status.notPossible}</div>}
          <CopyCard status={status} copy={copy} run={run} />
          {choosing}
          <CopySettings copy={copy} run={run} />
          <div className="setting">
            <div className="text">
              <span className="title">Another folder</span>
              <span className="desc">For a new drive, or when you moved the copy’s folder yourself (choose it again, and it goes on from there). The folder it has now stays as it is.</span>
            </div>
            <button type="button" className="btn" disabled={!!status.running || looking} onClick={() => void choose()}>Choose…</button>
          </div>
          <div className="setting">
            <div className="text">
              <span className="title">Stop keeping a second copy</span>
              <span className="desc">It isn’t updated any more. Its folder stays as it is; delete it yourself if you don’t want it.</span>
            </div>
            <button type="button" className="btn" disabled={!!status.running} onClick={() => setGiveUp(true)}>Stop…</button>
          </div>
        </>
      )}
      {giveUp && copy && (
        <ConfirmDialog title="Stop keeping a second copy?" confirm="Stop keeping it" onClose={() => setGiveUp(false)}
          onConfirm={async () => {
            await api.secondForget();
            say('The second copy isn’t kept up to date any more. Its folder is still there.', 'done');
            await reload();
          }}>
          The copy in {copy.path} isn’t updated any more. It stays there and still opens with the password it has now.
        </ConfirmDialog>
      )}
    </section>
  );
}

/** What a copy in the chosen folder would take, before anything is made. */
export function OfferCard({ offer: o, onYes, onOther }: { offer: SecondOffer; onYes: () => void; onOther: () => void }) {
  const [busy, setBusy] = useState(false);
  return (
    <div className="card second-offer">
      <b style={{ overflowWrap: 'anywhere' }}>{o.path}</b>
      {o.refused ? <div className="error">{o.refused}</div> : (
        <>
          <span className="muted">
            {o.again ? 'The second copy of this vault is there already. Only what is new or changed gets copied, and you are asked first if it has anything the vault lacks.'
              : `${formatBytes(o.bytes)} to copy${o.seconds != null ? `, ${roughTime(o.seconds)} the first time` : ''}${o.free != null ? ` (${formatBytes(o.free)} free there)` : ''}. Later only what is new or changed.`}
          </span>
          {!o.again && <span className="muted">It is made in the background. You can stop, lock or close the app at any time: it goes on where it stopped.</span>}
        </>
      )}
      <div className="row" style={{ gap: 8 }}>
        {!o.refused && (
          <button type="button" className="btn btn-primary" disabled={busy} onClick={() => {
            setBusy(true);
            onYes();
          }}>{o.again ? 'Use it' : 'Make the second copy'}</button>
        )}
        <button type="button" className="btn" onClick={onOther}>Another folder…</button>
      </div>
    </div>
  );
}

/** "1,240 files (3 only there), last updated 3 December 2026, 14:05". */
const side = (items: number | null, only: number, what: string, at: number | null) =>
  `${items == null ? 'number of files unknown' : plural(items, 'file')}${only ? ` (${only.toLocaleString()} only there)` : ''}${
    at ? `, ${what} ${new Date(at).toLocaleString('en-GB', { dateStyle: 'long', timeStyle: 'short' })}` : ''}`;

export function CopyCard({ status, copy: c, run }: { status: SecondStatus; copy: SecondCopy; run: (f: () => Promise<unknown>) => Promise<void> }) {
  const r = status.running;
  const h = headline(status);
  const [over, setOver] = useState(false);
  return (
    <>
      <div className="row" style={{ gap: 8, color: h.tone === 'bad' ? 'var(--danger)' : undefined }} role="status">
        {h.tone === 'good' ? <ShieldIcon size={18} /> : h.tone === 'bad' ? <WarnIcon size={18} /> : null} <b>{h.text}</b>
      </div>
      <div className="stats second-stats">
        <div className="stat"><span className="faint">Last update</span><b>{c.updatedAt != null ? ago(c.updatedAt) : 'not finished yet'}</b></div>
        <div className="stat"><span className="faint">Last check</span><b>{c.checkedAt != null ? ago(c.checkedAt) : 'never'}</b></div>
        <div className="stat"><span className="faint">In it</span><b>{c.updatedAt != null ? `${plural(c.items, 'file')} · ${formatBytes(c.bytes)}` : '–'}</b></div>
        <div className="stat"><span className="faint">Where</span><b style={{ overflowWrap: 'anywhere' }}>{c.path}{c.here ? '' : ' (not connected)'}</b></div>
      </div>
      {c.ask && (
        <div className="notice">
          <p style={{ margin: '0 0 10px' }}>{c.ask.text}</p>
          <p style={{ margin: '0 0 10px', lineHeight: 1.6 }}>
            The second copy: {side(c.ask.copyItems, c.ask.onlyCopy, 'last updated', c.ask.copyAt)}<br />
            The vault: {side(c.ask.vaultItems, c.ask.onlyVault, 'last saved', c.ask.vaultAt)}
          </p>
          <div className="row" style={{ gap: 8, flexWrap: 'wrap' }}>
            {c.ask.onlyCopy > 0 && (
              <button type="button" className="btn btn-sm btn-primary" disabled={!!r || !c.here} onClick={() => void run(() => api.secondBring())}
                title="What only the copy has is stored in the vault again, in the folder “Recovered”. Nothing is deleted on either side.">Bring them into the vault</button>
            )}
            {!c.ask.left && <button type="button" className="btn btn-sm" disabled={!!r} onClick={() => void run(() => api.secondLeave())}>Leave the copy as it is</button>}
            <button type="button" className="btn btn-sm" disabled={!!r || !c.here} onClick={() => void run(() => api.secondUpdate(c.ask!.id))}>{c.ask.yes}</button>
          </div>
        </div>
      )}
      {c.full && !c.ask && (
        <div className="notice row-between">
          <span>There isn’t enough room on its drive for an update beside the old copy. A bigger drive helps best. The last way out is to delete the old copy and make it anew.</span>
          <button type="button" className="btn btn-sm" disabled={!!r || !c.here} onClick={() => setOver(true)}>Start the copy over…</button>
        </div>
      )}
      {over && (
        <ConfirmDialog title="Start the second copy over?" confirm="Delete the old copy and start" danger onClose={() => setOver(false)}
          onConfirm={() => run(() => api.secondUpdate(null, true))}>
          The old copy is deleted first. Until the new one is done there is <b>no second copy</b>: if the vault’s drive fails in that time, everything is lost.
          The vault itself isn’t touched.
        </ConfirmDialog>
      )}
      {c.repairable > 0 && (
        <div className="notice row-between">
          <span>{c.repairable === 1 ? '1 file is' : `${c.repairable} files are`} damaged or missing in the vault, but good in the second copy.</span>
          <button type="button" className="btn btn-sm" disabled={!!r || !c.here} onClick={() => void run(() => api.secondRepair(null))}>Repair</button>
        </div>
      )}
      {c.trouble && !c.ask && <div className="notice">The last update by itself didn’t work: {c.trouble}</div>}
      {c.oldPassword && (
        <div className="notice">The password or the recovery key was changed since the last update. Until the next one, the copy still opens with the old one.</div>
      )}
      <div className="row" style={{ gap: 8, flexWrap: 'wrap' }}>
        <button type="button" className="btn btn-primary" disabled={!!r || !c.here} onClick={() => void run(() => api.secondUpdate())}>
          {c.updatedAt == null ? 'Go on' : 'Update now'}
        </button>
        <button type="button" className="btn" disabled={!!r || !c.here || c.updatedAt == null} onClick={() => void run(() => api.secondCheck())}
          title={`Reads the ${c.checkBegun ? 'rest of the copy' : 'whole copy'} back. What is damaged there is written again from the vault.`}>
          <ShieldIcon /> {c.checkBegun ? 'Go on checking it' : 'Check it'}
        </button>
        {c.checkBegun && !r && (
          <button type="button" className="btn" disabled={!c.here} onClick={() => void run(() => api.secondCheck(true))} title="Reads the whole copy back, also what was checked already.">Check from the start</button>
        )}
        {r && <span className="muted">{runningText(r)}</span>}
        {r && <button type="button" className="btn" onClick={() => void api.cancelTask('second')}>Stop</button>}
      </div>
      {c.check && <p className="faint" style={{ margin: 0 }}>{c.check}</p>}
      <p className="faint" style={{ margin: 0, lineHeight: 1.6 }}>
        To use it when the vault is gone: lock, choose “Open vault folder…” on the start screen, and pick this folder.
      </p>
    </>
  );
}

function CopySettings({ copy: c, run }: { copy: SecondCopy; run: (f: () => Promise<unknown>) => Promise<void> }) {
  const set = (when: SecondWhen, days: number) => void run(() => api.secondSettings(when, days));
  return (
    <>
      <div className="setting">
        <div className="text">
          <label className="title" htmlFor="second-when">Update it by itself</label>
          <span className="desc">In the background while the vault is open and the copy’s drive is connected. Only what is new or changed is copied, and it waits while you add files or use the window.</span>
        </div>
        <select id="second-when" className="input" value={c.when} onChange={(e) => set(e.target.value as SecondWhen, c.remindDays)}>
          {WHEN.map(([v, label]) => <option key={v} value={v}>{label}</option>)}
        </select>
      </div>
      <div className="setting">
        <div className="text">
          <label className="title" htmlFor="second-remind">Remind me</label>
          <span className="desc">A short message when the last update is that long ago, at most once a day.</span>
        </div>
        <select id="second-remind" className="input" value={c.remindDays} onChange={(e) => set(c.when, Number(e.target.value))}>
          {REMIND.some(([d]) => d === c.remindDays) ? null : <option value={c.remindDays}>After {c.remindDays} days</option>}
          {REMIND.map(([d, label]) => <option key={d} value={d}>{label}</option>)}
        </select>
      </div>
    </>
  );
}

/** Beside a damage report: take the damaged originals from the second copy (only there when there is one). */
export function RepairFromCopy({ ids }: { ids: number[] }) {
  const { status } = useSecond();
  const [error, setError] = useState<string | null>(null);
  const c = status?.copy;
  if (!c || c.updatedAt == null || !ids.length) return null;
  const r = status?.running;
  return (
    <div className="notice row-between">
      <span>
        {error ?? (!c.here ? 'You have a second copy of this vault. Connect its drive to repair them from it.'
          : r?.what === 'repair' ? runningText(r) : 'You have a second copy of this vault: what is still good there can be taken from it.')}
      </span>
      <button type="button" className="btn btn-sm btn-primary" disabled={!c.here || !!r} onClick={() => {
        setError(null);
        api.secondRepair(ids).catch((e) => setError(errText(e)));
      }}>Repair from it</button>
    </div>
  );
}

/** Beside "Items without their file": the button that takes them from the second copy, when it has them. */
export function MissingFromCopy({ onDone }: { onDone: () => void }) {
  const [m, setM] = useState<SecondMissing | null>(null);
  useEffect(() => {
    let on = true;
    api.secondMissing().then((x) => on && setM(x), () => {});
    return () => {
      on = false;
    };
  }, []);
  if (!m?.set || (m.here && !m.items.length)) return null;
  return (
    <div className="notice row-between" style={{ marginTop: 10 }}>
      <span>{m.here ? `The second copy still has ${m.items.length === 1 ? '1 of these files' : `${m.items.length} of these files`}.`
        : 'You have a second copy of this vault, which may still have them. Connect its drive, then open this again (Settings → Free up space).'}</span>
      {m.here && <button type="button" className="btn btn-sm btn-primary" onClick={() => void api.secondRepair(m.items).then(onDone, (e) => say(errText(e), 'problem'))}>Get them from the second copy</button>}
    </div>
  );
}

/** The start screen, for the folder of a second copy: what it is, and using it as the vault after all. */
export function SecondCopyPanel(props: { vault: VaultEntry; busy: boolean; error: string | null; onUse: () => void; onForget: () => void }) {
  return (
    <>
      <div className="field" style={{ gap: 6 }}>
        <span className="muted" style={{ fontSize: 13 }}>Second copy</span>
        <h1 style={{ fontSize: 24 }}>{props.vault.name}</h1>
      </div>
      <p className="lead" style={{ fontSize: 14 }}>
        This is the second copy of a vault. The app keeps it up to date from that vault, so normally you open the vault itself.
      </p>
      <p className="lead" style={{ fontSize: 14 }}>
        Is the vault gone or broken? Then use this one instead: it opens with the same password, has everything from its last update, and is a
        vault of its own from then on.
      </p>
      <ErrorBox error={props.error} />
      <button type="button" className="btn btn-primary" disabled={props.busy} onClick={props.onUse}>
        {props.busy ? <Busy label="Opening…" /> : 'Use it as my vault'}
      </button>
      <div className="row-between">
        <span />
        <button type="button" className="link" style={{ color: 'var(--faint)' }} onClick={props.onForget}>Remove from list</button>
      </div>
    </>
  );
}
