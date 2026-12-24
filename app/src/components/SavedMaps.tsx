// Settings → AI & 3D: the 3D data (depth maps and outlines) saved in the
// vault (pictures only): how many and how big, clearing them, and working
// out the missing ones or all of them again in the background (prepare.ts),
// with progress and Stop.

import { getSwitch, setSwitch } from '../switches';
import { errText } from '../text';
import { useEffect, useState, useSyncExternalStore } from 'react';
import { api, type DerivedStats, type ViewerSettings } from '../api';
import { onSavedChange } from '../derived';
import { forgetMade, onRebuild, outlinesToo, prepareVault, rebuildState, setOutlinesToo, stopRebuild, type PrepareRequest } from '../prepare';
import { Delete3DData } from './Delete3DData';
import { ConfirmDialog } from './Dialogs';
import { PrepareAllDialog } from './PrepareAll';
import { Toggle } from './Toggle';

function mb(b: number): string {
  if (!b) return '0 MB';
  return b >= 1e9 ? `${(b / 1e9).toFixed(1)} GB` : b < 1e6 ? `${(b / 1e6).toFixed(1)} MB` : `${Math.round(b / 1e6)} MB`;
}

export function SavedMapsSection(props: { viewer: ViewerSettings; setViewer: (patch: Partial<ViewerSettings>) => void }) {
  const [stats, setStats] = useState<DerivedStats | null>(null);
  const [ask, setAsk] = useState<'clear' | 'again' | null>(null);
  const [del, setDel] = useState(false);
  const [all, setAll] = useState<PrepareRequest | null>(null);
  /** The missing ones: at once for the models in use; for every installed model it asks first. */
  const missing = (onlyFaces: boolean) => {
    setNote(null);
    if (!inUse) setAll({ what: 'the whole vault', filters: [{ kinds: ['image'] }], again: false, onlyFaces });
    else if (prepareVault(false, onlyFaces, true) === 'already') setNote('Already working on that.');
  };
  // Only the models in use (remembered on this computer); untick for every installed model.
  const [inUse, setInUseRaw] = useState(() => { try { return getSwitch('mv-prep-inuse') !== '0'; } catch { return true; } });
  const setInUse = (v: boolean) => { setInUseRaw(v); try { setSwitch('mv-prep-inuse', v ? '1' : '0'); } catch { /* fine */ } };
  const [outlines, setOutlinesRaw] = useState(outlinesToo);
  const setOutlines = (v: boolean) => { setOutlinesRaw(v); setOutlinesToo(v); };
  const [note, setNote] = useState<string | null>(null);
  const job = useSyncExternalStore(onRebuild, rebuildState);
  const load = () => void api.derivedStats().then(setStats).catch(() => setStats(null));
  useEffect(load, []);
  // The count follows as maps are saved (at most twice a second).
  useEffect(() => {
    let t: ReturnType<typeof setTimeout> | null = null;
    const off = onSavedChange(() => {
      if (!t) t = setTimeout(() => { t = null; load(); }, 500);
    });
    return () => {
      off();
      if (t) clearTimeout(t);
    };
  }, []);
  useEffect(() => {
    if (!job.running) load();
  }, [job.running]);
  const pictures = stats ? Math.max(stats.depthCount, stats.outlineCount) : 0;
  const bytes = stats ? stats.depthBytes + stats.outlineBytes + (stats.layerBytes ?? 0) : 0;
  const clear = async () => {
    try {
      const n = await api.derivedClear('pictures');
      forgetMade();
      setNote(n ? `Cleared ${n.toLocaleString()} saved ${n === 1 ? 'map' : 'maps'}.` : 'Nothing to clear.');
    } catch (e) {
      setNote(`Couldn't clear them: ${errText(e)}`);
    }
    load();
  };
  return (
    <div className="saved-maps" style={{ marginTop: 18 }}>
      <h3 style={{ margin: '0 0 4px', fontSize: 14 }}>Saved 3D data</h3>
      <p className="muted" style={{ margin: '0 0 8px', lineHeight: 1.6 }}>
        Once a picture's depth or subject outline is worked out it's saved in the vault (encrypted), so it never has to
        be worked out again. Pictures only. Preparing works them out for the depth and outline models in use (the ones chosen in
        the 3D settings) or, if you switch that off below, for every installed one; it also makes the
        layers and the border the effects switched on now draw (the subject on its own, the filled-in background, the painted edges),
        so those start at once. To prepare one folder or person, right-click it and
        choose 3D data ›. It all runs in the background (see the ring in the title bar).
      </p>
      <div style={{ marginBottom: 10 }}>
        <Toggle title="Only the models in use" desc="Prepares with the depth and outline models chosen in the 3D settings. Off: every installed model gets its own data, which takes longer and more space."
          on={inUse} set={setInUse} />
        {inUse && (
          <Toggle title="Outlines even when nothing uses them" desc="Off: subject outlines, by far the slowest part, are only worked out while an effect that needs them is on (Lift-off, Layered 3D, sharper edges, 3D only on the subject, Focus on the subject). On: always, so those effects start at once when you switch them on later."
            on={outlines} set={setOutlines} />
        )}
      </div>
      <div className="row" style={{ gap: 10, flexWrap: 'wrap', alignItems: 'center' }}>
        <span>{stats ? `${pictures.toLocaleString()} ${pictures === 1 ? 'picture' : 'pictures'}, ${mb(bytes)}` : '…'}</span>
        <button type="button" className="btn btn-sm" disabled={job.running || !stats || bytes === 0} onClick={() => setAsk('clear')}>Clear them</button>
        <button type="button" className="btn btn-sm" title="Only the pictures that don't have saved 3D data yet"
          onClick={() => missing(false)}>Work out the missing ones</button>
        <button type="button" className="btn btn-sm" title="Only the pictures the face scan found a face in (not only poor faces); pictures not scanned yet are left out"
          onClick={() => missing(true)}>Work out the missing ones, pictures with faces only</button>
        <button type="button" className="btn btn-sm" disabled={job.running} onClick={() => setAsk('again')}>Work them all out again</button>
        <button type="button" className="btn btn-sm" disabled={!stats || bytes === 0} title="Choose which models, and which pictures (for example only those without faces, like screenshots)" onClick={() => setDel(true)}>Delete 3D data…</button>
      </div>
      {(job.running || job.note) && (
        <div className="row" style={{ gap: 10, marginTop: 8, alignItems: 'center' }} role="status">
          <span className="faint">
            {job.running && job.total > 0 ? `Working out ${job.done.toLocaleString()} of ${job.total.toLocaleString()} maps in ${job.what}…` : ''}
            {job.note ? `${job.running && job.total > 0 ? ' ' : ''}${job.note}` : ''}
          </span>
          {job.running && job.waiting > 0 && <span className="faint">({job.waiting} more waiting)</span>}
          {job.running && <button type="button" className="btn btn-sm" onClick={stopRebuild}>Stop</button>}
        </div>
      )}
      {note && !job.running && <div className="faint" style={{ marginTop: 6 }}>{note}</div>}
      <div style={{ marginTop: 12 }}>
        <Toggle title="Prepare while idle" desc="With a 3D or subject effect on: after 20 seconds without mouse or keyboard, the pictures in the open folder are worked out ahead (the next ones with their layers and border too). It waits while something plays or a 3D picture moves by itself, while background work is paused, and while you use another program or one needs the graphics card."
          on={props.viewer.depthIdlePrepare !== false} set={(v) => props.setViewer({ depthIdlePrepare: v })} />
      </div>
      {all && (
        <PrepareAllDialog request={all} onClose={() => setAll(null)} onStarted={(r) => { if (r === 'already') setNote('Already working on that.'); }} />
      )}
      {del && (
        <Delete3DData what="the whole vault" folders={[]} ids={[]} filters={[{ kinds: ['image'] }]} onClose={() => setDel(false)}
          onDone={(text) => { setNote(text); load(); }} />
      )}
      {ask === 'clear' && (
        <ConfirmDialog title="Delete all saved 3D data of pictures?" confirm="Delete 3D data" danger onClose={() => setAsk(null)}
          onConfirm={() => { setAsk(null); void clear(); }}>
          They're worked out again when needed (pictures take a moment longer to start in 3D). Your pictures don't change.
          Videos' and GIFs' prepared 3D stays (it has its own button under Videos and GIFs).
        </ConfirmDialog>
      )}
      {ask === 'again' && (
        <ConfirmDialog title="Work them all out again?" confirm="Clear and work them out" onClose={() => setAsk(null)}
          onConfirm={() => { setAsk(null); setNote(null); prepareVault(true, false, inUse); }}>
          Every picture in the vault gets its saved 3D data cleared and worked out again in the background,{' '}
          {inUse ? 'for the models in use (outlines too, when there are some already or an effect uses them); what other models made stays' : 'for every installed model'}.
          It can take a while; you can stop it at any time.
        </ConfirmDialog>
      )}
    </div>
  );
}
