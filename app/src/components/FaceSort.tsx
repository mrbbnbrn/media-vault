// "47 of these are Baran — put them in his folder?" after an import
// (facesort.ts). Move them, or make free copies (no extra space), or not.

import { errText } from '../text';
import { inFolderName, noSpaceCopies } from '../words';
import { say } from '../messages';
import { moveHome } from '../back';
import { useCallback, useEffect, useRef, useState } from 'react';
import { api, thumbUrl } from '../api';
import { dismissOffer, openSortAll, openUnreadable, useSortAllOpen, useSortOffers, useSortScope, useUnreadable, watchImports, type Offer, type SortScope } from '../facesort';
import { askFaceScan, faceScan, onFaceScanDone, useFaceScan } from '../ml/facescan';
import { FaceUnreadableDialog } from './FaceUnreadable';
import { ScanLine } from './ScanLine';
import { Modal } from './Dialogs';
import { plural, type Did } from '../undo';
import { CloseIcon, FaceIcon } from './Icons';
import './people.css';
import { calmly } from '../calm';

export function FaceSortOffer(props: {
  /** Record an undoable change (Library's toast + Ctrl+Z). */
  did: Did;
  onChanged: () => void;
}) {
  useEffect(() => watchImports(), []);
  const offers = useSortOffers();
  const sortAll = useSortAllOpen();
  const scope = useSortScope();
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const o = offers[0];
  const unreadable = useUnreadable();
  const dialog = (
    <>
      {sortAll && <SortAllDialog key={scope ? `${scope.folder ?? ''}:${scope.ids?.join(',') ?? ''}` : 'all'} scope={scope} did={props.did} onChanged={props.onChanged} onClose={() => openSortAll(false)} />}
      {unreadable && <FaceUnreadableDialog scope={unreadable} />}
    </>
  );
  if (!o) return dialog;
  const ids = o.items.map((i) => i.id);
  const n = ids.length;
  const run = async (how: 'move' | 'copy') => {
    setBusy(true);
    setErr(null);
    try {
      await placeInFolder(ids, o.folder, o.name, how, props.did);
      dismissOffer(o.folder);
      props.onChanged();
    } catch (e) {
      setErr(errText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <>
    {dialog}
    <div className="sort-offer" role="dialog" aria-label={`Sort photos of ${o.name}`}>
      <div className="row-between">
        <b><FaceIcon size={13} /> {n.toLocaleString()} of the new {n === 1 ? 'item shows' : 'items show'} {o.name}</b>
        <button type="button" className="link" aria-label="Not now" onClick={() => dismissOffer(o.folder)}><CloseIcon size={12} /></button>
      </div>
      <div className="faces">
        {o.items.slice(0, 6).map((it) => <img key={it.id} src={thumbUrl(it.id)} alt="" loading="lazy" />)}
      </div>
      <span className="faint">Put them in {o.name}'s folder? They're already on {o.name}'s page either way.{(o.elsewhere?.length ?? 0) > 0 && ` ${stays(o.elsewhere!.length, o.elsewhere!)}`}</span>
      {err && <span className="error" style={{ margin: 0 }}>{err}</span>}
      <div className="row" style={{ gap: 6, flexWrap: 'wrap' }}>
        <button type="button" className="btn btn-sm btn-primary" disabled={busy} onClick={() => run('move')}>Move them</button>
        <button type="button" className="btn btn-sm" disabled={busy} title="They stay here too; a copy takes no space" onClick={() => run('copy')}>Copy them</button>
        <button type="button" className="btn btn-sm ghost" disabled={busy} onClick={() => dismissOffer(o.folder)}>Not now</button>
      </div>
      <button type="button" className="link" style={{ alignSelf: 'flex-start', fontSize: 12 }}
        onClick={() => { for (const x of offers) dismissOffer(x.folder); openSortAll(); }}>
        {offers.length > 1 ? `Go through all ${offers.length} people…` : 'Sort everyone into their folders…'}
      </button>
    </div>
    </>
  );
}

/** "2 of them are in Baran's folder: they stay there and are copied (that takes no space)." */
function stays(n: number, elsewhere: [number, string][]): string {
  const names = [...new Set(elsewhere.map((x) => x[1]))];
  const whose = names.length === 1 ? `${names[0]}'s folder` : "other people's folders";
  return `${n.toLocaleString()} of them ${n === 1 ? 'is' : 'are'} in ${whose}: ${n === 1 ? 'it stays there and is' : 'they stay there and are'} copied (that takes no space).`;
}

/** Puts items in a person's folder, undoably: 'move' moves them, but those in
 *  another person's folder stay there and are free-copied; 'copy' copies all. */
export async function placeInFolder(asked: number[], folder: number, name: string, how: 'move' | 'copy', did: Did) {
  // As things are now: since the list was made, some may have been moved for somebody else, or copied here already.
  const now = (await api.facesSortAll({ ids: asked })).offers.find((o) => o.folder === folder);
  if (!now?.items.length) return void say(`They are in ${name}'s folder already.`, 'note');
  const theirs = new Set(now.elsewhere?.map((x) => x[0]));
  const copy = now.items.filter((i) => how === 'copy' || theirs.has(i.id)).map((i) => i.id);
  const move = now.items.filter((i) => !copy.includes(i.id));
  const made = copy.length ? await api.freeCopy(copy, folder) : [];
  const ids = move.map((i) => i.id);
  const before = new Map<number | null, number[]>();
  for (const it of move) before.set(it.folderId, [...(before.get(it.folderId) ?? []), it.id]);
  let moved = 0;
  try {
    if (ids.length) await api.moveItems(ids, folder);
    moved = ids.length;
  } finally {
    // (Also when the moving failed: the copies can be undone.)
    if (moved || made.length) {
      did(!made.length ? `Moved ${plural(moved, 'item')} to “${name}”`
        : !moved ? `Made ${noSpaceCopies(made.length)} ${inFolderName(name)}`
          : `Moved ${plural(moved, 'item')} to “${name}” and made ${noSpaceCopies(made.length)} there`, async () => {
        const said = moved ? await moveHome(before, made.length > 0) : undefined;
        if (made.length) {
          await api.deleteItems(made);
          await api.deleteForever(made);
        }
        return said;
      }, made.length ? undefined : () => api.moveItems(ids, folder));
    }
  }
}

/** "Sort people into their folders": every recognised person, one at a time,
 *  with the photos of them that aren't in their folder yet. Nothing moves
 *  unless you say so. */
export function SortAllDialog(props: { scope?: SortScope | null; did: Did; onChanged: () => void; onClose: () => void }) {
  const scope = props.scope ?? null;
  const [notScanned, setNotScanned] = useState({ waiting: 0, unscanned: 0, failed: 0, people: 1 });
  const [list, setList] = useState<Offer[] | null>(null);
  const [skipped, setSkipped] = useState<Set<number>>(() => new Set());
  const [unticked, setUnticked] = useState<Set<number>>(() => new Set());
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [done, setDone] = useState(0);
  // Scanned since the list was made (the list only changes when you say so, or when the scan is done).
  const scan = useFaceScan();
  const doneThen = useRef(0);
  const more = Math.max(0, (scan?.done ?? 0) - doneThen.current);
  const [loading, setLoading] = useState(false);
  const asking = useRef<Promise<void> | null>(null);
  const load = useCallback((): Promise<void> => {
    // One at a time: a second wish while one runs waits for that answer.
    asking.current ??= (async () => {
      setLoading(true);
      const done = faceScan()?.done ?? 0;
      try {
        const r = await api.facesSortAll(scope ? { ids: scope.ids, folder: scope.folder } : undefined);
        doneThen.current = done;
        setList(r?.offers ?? []);
        setNotScanned({ waiting: r?.waiting ?? 0, unscanned: r?.unscanned ?? 0, failed: r?.failed ?? 0, people: r?.people ?? 1 });
      } catch (e) {
        setErr(errText(e));
        setList((l) => l ?? []);
      } finally {
        asking.current = null;
        setLoading(false);
      }
    })();
    return asking.current;
  }, [scope]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    void load();
  }, [load]);
  // The scan is done: everything is known now, once you pause.
  useEffect(() => onFaceScanDone(() => calmly('face-sort', () => {
    doneThen.current = 0;
    void load();
  })), [load]);
  const scanFirst = async () => {
    if (!scope) return;
    try {
      await askFaceScan(scope.folder != null ? { folder: scope.folder } : { ids: scope.ids ?? [] }, scope.label);
      await load();
    } catch (e) {
      setErr(errText(e));
    }
  };
  const scanLine = (
    <>
      <ScanLine />
      {(notScanned.waiting > 0 || (scope && (notScanned.unscanned > 0 || notScanned.failed > 0))) && (
        <p className="faint" style={{ margin: 0, fontSize: 12 }}>
          {notScanned.waiting > 0 && <>
            {scope ? `${plural(notScanned.waiting, 'item is', 'items are')} still being scanned for faces.` : 'Faces are still being looked for.'}{' '}
            {more > 0
              ? <button type="button" className="link" disabled={loading} onClick={() => void load()}>{loading ? 'Looking…' : `Refresh (${more.toLocaleString()} more scanned)`}</button>
              : 'The list is made again when the scan is done.'}{' '}
          </>}
          {scope && notScanned.unscanned > 0 && <>
            {plural(notScanned.unscanned, "item hasn't", "items haven't")} been scanned for faces yet.{' '}
            <button type="button" className="link" onClick={scanFirst}>Scan {notScanned.unscanned === 1 ? 'it' : 'them'} now</button>{' '}
          </>}
          {scope && notScanned.failed > 0 && <>
            {notScanned.failed.toLocaleString()} couldn't be read.{' '}
            <button type="button" className="link" onClick={() => openUnreadable({ folder: scope.folder ?? null, ids: scope.ids, label: scope.label })}>Show</button>
          </>}
        </p>
      )}
    </>
  );
  const left = (list ?? []).filter((o) => !skipped.has(o.folder));
  const o = left[0];
  const total = list ? list.length : 0;
  const ticked = o ? o.items.filter((i) => !unticked.has(i.id)) : [];
  // Whose folder a photo is in already: it stays there, and is copied.
  const theirs = new Map(o?.elsewhere ?? []);
  const nCopy = ticked.filter((i) => theirs.has(i.id)).length;
  const nMove = ticked.length - nCopy;
  const act = async (how: 'move' | 'copy') => {
    if (!o || !ticked.length) return;
    setBusy(true);
    setErr(null);
    try {
      await placeInFolder(ticked.map((i) => i.id), o.folder, o.name, how, props.did);
      setDone((d) => d + 1);
      setSkipped((s) => new Set(s).add(o.folder));
      setUnticked(new Set());
      props.onChanged();
      await load(); // a group photo may have moved out of someone else's list
    } catch (e) {
      setErr(errText(e));
    } finally {
      setBusy(false);
    }
  };
  const skip = () => {
    if (!o) return;
    setSkipped((s) => new Set(s).add(o.folder));
    setUnticked(new Set());
  };
  return (
    <Modal title={scope ? `Sort into person folders: ${scope.label}` : 'Sort people into their folders'} onClose={props.onClose} wide>
      {list === null && <span className="faint">Looking at who is where…</span>}
      {scanLine}
      {list !== null && !o && (
        <>
          <p className="muted" style={{ margin: 0 }}>
            {total === 0 && notScanned.people === 0 ? 'Nobody has been named yet, so there is nobody to sort by. Open People, say who someone is once, and their photos are found here.' : total === 0 ? (scope ? 'Nobody recognised in these is outside their folder.' : 'Everyone recognised is already in their folder.') : done ? `Done: ${plural(done, 'person', 'people')} sorted.` : 'Nothing left to sort.'}
          </p>
          <div className="row" style={{ justifyContent: 'flex-end' }}>
            <button type="button" className="btn btn-primary" onClick={props.onClose}>Close</button>
          </div>
        </>
      )}
      {o && (
        <>
          <div className="row-between">
            <b><FaceIcon size={14} /> {o.name}</b>
            <span className="faint" style={{ fontSize: 12 }}>Person {total - left.length + 1} of {total}</span>
          </div>
          <p className="muted" style={{ margin: 0, fontSize: 13 }}>
            {plural(o.items.length, 'photo shows', 'photos show')} {o.name} but {o.items.length === 1 ? "isn't" : "aren't"} in {o.name}'s folder.
            Untick any you want to leave where they are.{theirs.size > 0 && ` ${stays(theirs.size, [...theirs])}`}
          </p>
          <div className="sortall-grid">
            {o.items.map((it) => {
              const on = !unticked.has(it.id);
              return (
                <button key={it.id} type="button" className={`sortall-tile${on ? ' on' : ''}`} aria-pressed={on} title={theirs.has(it.id) ? `${it.name} · in ${theirs.get(it.id)}'s folder: it stays there and is copied` : it.name}
                  onClick={() => setUnticked((u) => { const n = new Set(u); if (n.has(it.id)) n.delete(it.id); else n.add(it.id); return n; })}>
                  <img src={thumbUrl(it.id)} alt="" loading="lazy" draggable={false} />
                  {on && <span className="tick" aria-hidden="true">✓</span>}
                  {theirs.has(it.id) && <span className="sortall-at">{theirs.get(it.id)}</span>}
                </button>
              );
            })}
          </div>
          {err && <div className="error" role="alert">{err}</div>}
          <div className="row" style={{ gap: 8, flexWrap: 'wrap', justifyContent: 'flex-end' }}>
            <span className="faint" style={{ marginRight: 'auto', fontSize: 12 }}>{ticked.length} of {o.items.length} ticked · Ctrl+Z undoes</span>
            <button type="button" className="btn ghost" disabled={busy} onClick={skip}>Skip {o.name}</button>
            {(nMove > 0 || !ticked.length) && <button type="button" className="btn" disabled={busy || !ticked.length} title="They stay here too; a copy takes no space" onClick={() => act('copy')}>Copy {plural(ticked.length, 'photo')}</button>}
            <button type="button" className="btn btn-primary" disabled={busy || !ticked.length} onClick={() => act('move')}>
              {!nCopy ? `Move ${plural(ticked.length, 'photo')}` : !nMove ? `Copy ${plural(nCopy, 'photo')}` : `Move ${nMove.toLocaleString()}, copy ${nCopy.toLocaleString()}`}
            </button>
          </div>
        </>
      )}
    </Modal>
  );
}
