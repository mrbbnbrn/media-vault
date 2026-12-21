// Look-alikes: groups of pictures that look the same (burst shots, the same
// pose again, re-saved or resized copies), like Baro Alarm's similar-photo
// finder. The best one of each group is kept (★); the others start out
// marked (lookmarks.ts: not on "Loose", no favourites, no exact copies kept in
// another folder), and the bar at the bottom moves the marked ones to the trash.

import { useEffect, useMemo, useState } from 'react';
import { api, thumbUrl, type Item, type SimilarLevel } from '../api';
import { onFingerprintProgress } from '../fingerprint';
import { endJob } from '../jobs';
import { noteMark, onlyVisible, startMarks, stillThere, toStoreOnce } from '../lookmarks';
import { say } from '../messages';
import { formatBytes } from '../theme';
import { count, errText } from '../text';
import { plural } from '../undo';
import { NO_FOLDER } from '../words';

const LEVELS: { id: SimilarLevel | 'exact'; label: string; hint: string }[] = [
  { id: 'exact', label: 'Exact copies', hint: 'byte-for-byte the same file' },
  { id: 'strict', label: 'Strict', hint: 'nearly identical only' },
  { id: 'normal', label: 'Normal', hint: 're-saved, resized and burst shots' },
  { id: 'loose', label: 'Loose', hint: 'catches more, with more mistakes' },
];

// Kept while the app is open.
let lastLevel: SimilarLevel | 'exact' = 'normal';
let lastVideos = false;

export function LookAlikes(props: {
  folder: number | null;
  folderName: string | null;
  /** Only look-alikes among these items (a selection), with what to call them. */
  only?: number[];
  onlyLabel?: string;
  /** Changes when the groups have to be worked out again (the page opened, an undo, "Reset marks"). */
  tick: number;
  /** Everything of the groups that is still in the library (what went to the trash leaves its group at once). */
  here: Item[];
  marked: Set<number>;
  setMarked: (s: Set<number>) => void;
  onGroups: (groups: Item[][]) => void;
  onOpen: (group: Item[], id: number) => void;
  onAllFolders: () => void;
  folderNameOf: (id: number) => string | undefined;
}) {
  const [level, setLevelState] = useState<SimilarLevel | 'exact'>(lastLevel);
  const [videos, setVideos] = useState(lastVideos);
  const [found, setGroups] = useState<Item[][] | null>(null);
  const { here, marked, setMarked } = props;
  const groups = useMemo(() => found && stillThere(found, new Set(here.map((i) => i.id))), [found, here]);
  useEffect(() => {
    const rest = groups && onlyVisible(marked, groups);
    if (rest) setMarked(rest);
  }, [groups, marked, setMarked]);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [fp, setFp] = useState<{ total: number; done: number } | null>(null);
  const [fpTick, setFpTick] = useState(0);
  const [storing, setStoring] = useState(false);

  const setLevel = (l: SimilarLevel | 'exact') => {
    lastLevel = l;
    setLevelState(l);
  };

  // Fingerprints are made in the background; regroup when a batch is finished.
  useEffect(() => {
    let wasDone = -1;
    const upd = () =>
      api.similarStatus().then((s) => {
        setFp(s);
        if (s.done >= s.total && wasDone >= 0 && wasDone < s.total) setFpTick((t) => t + 1);
        wasDone = s.done;
      }).catch(() => {});
    upd();
    return onFingerprintProgress(upd);
  }, []);

  useEffect(() => {
    let live = true;
    setBusy(true);
    setErr(null);
    // Which of them are exact copies (those in different folders don't start out marked).
    const same = level === 'loose' ? Promise.resolve([]) : api.exactGroups(props.folder);
    (level === 'exact' ? same : Promise.all([api.similarGroups(level, props.folder, videos), same]).then((r) => r[0]))
      .then(async (all) => {
        const copyOf = new Map((await same).flatMap((x) => x.map((i) => [i.id, x[0].id] as const)));
        if (!live) return;
        // A selection: only the groups' members that are in it, and groups still of two or more.
        const keep = props.only ? new Set(props.only) : null;
        const g = keep ? all.map((x) => x.filter((i) => keep.has(i.id))).filter((x) => x.length > 1) : all;
        setGroups(g);
        props.onGroups(g);
        props.setMarked(startMarks(g, { loose: level === 'loose', same: (id) => copyOf.get(id) }));
      })
      .catch((e) => live && setErr(String(e)))
      .finally(() => live && setBusy(false));
    return () => {
      live = false;
    };
  }, [level, videos, props.folder, props.tick, fpTick, props.only]); // eslint-disable-line react-hooks/exhaustive-deps

  const toggle = (id: number) => {
    const n = new Set(props.marked);
    if (n.has(id)) n.delete(id);
    else n.add(id);
    noteMark(id, n.has(id));
    props.setMarked(n);
  };
  const once = level === 'exact' && groups ? toStoreOnce(groups, marked) : null;
  const storeOnce = async () => {
    setStoring(true);
    // (A moment later: its last progress message may come after the answer.)
    const over = (how: Parameters<typeof endJob>[1]) => void setTimeout(() => endJob('once', how), 300);
    try {
      const r = await api.storeItemsOnce(once!.groups);
      const left = r.left ? ` ${plural(r.left, 'file was', 'files were')} left alone: unreadable, or not the same after all.` : '';
      over({ summary: r.stopped ? 'Storing copies once: stopped' : `Stored once: ${plural(r.items, 'copy', 'copies')}` });
      say(`${r.stopped ? 'Stopped. ' : ''}${r.items ? `${plural(r.items, 'copy takes', 'copies take')} no space of ${r.items === 1 ? 'its' : 'their'} own any more: ${formatBytes(r.bytes)} freed. Every picture is still in its folder.` : 'Nothing was changed.'}${left}`,
        r.items || r.stopped ? 'done' : 'note');
    } catch (e) {
      over({ failed: true });
      say(`Couldn't store the copies once: ${errText(e)}`, 'problem');
    } finally {
      setStoring(false);
      setFpTick((t) => t + 1);
    }
  };
  const markedBytes = (groups ?? []).flat().filter((i) => props.marked.has(i.id)).reduce((a, i) => a + i.size, 0);
  const pending = fp && fp.done < fp.total;

  return (
    <div className="looks">
      <div className="looks-head">
        <div role="group" aria-label="Sensitivity" className="seg">
          {LEVELS.map((l) => (
            <button key={l.id} type="button" className={level === l.id ? 'on' : ''} title={l.hint} onClick={() => setLevel(l.id)}>{l.label}</button>
          ))}
        </div>
        <label className="check" title="Videos are compared by their thumbnail">
          <input type="checkbox" checked={videos} onChange={(e) => { lastVideos = e.target.checked; setVideos(e.target.checked); }} />
          Include videos
        </label>
        {props.only && (
          <span className="faint" style={{ fontSize: 13 }}>
            Only among {props.onlyLabel ?? 'the selection'} · <button type="button" className="link" onClick={props.onAllFolders}>whole library</button>
          </span>
        )}
        {!props.only && props.folder != null && (
          <span className="faint" style={{ fontSize: 13 }}>
            Only in “{props.folderName}” · <button type="button" className="link" onClick={props.onAllFolders}>whole library</button>
          </span>
        )}
        {busy && <span className="faint" style={{ fontSize: 13 }}>Comparing…</span>}
      </div>

      {pending && (
        <div className="info">Comparing pictures: {count(fp!.done)} of {count(fp!.total)}. Groups update when it's done.</div>
      )}
      {err && <div className="error" role="alert">{err}</div>}

      {groups && groups.length > 0 && (
        <p className="faint" style={{ margin: 0, fontSize: 13 }}>
          {plural(groups.length, 'group')} · {plural(props.marked.size, 'picture')} marked{props.marked.size > 0 && ` (${formatBytes(markedBytes)})`}.
          ★ = the best of each group (favourite, sharpest, biggest, most viewed, oldest). Click a picture to mark or unmark it; double-click to open.
          {level === 'loose' && ' Nothing is marked by itself on “Loose”: some of these only look alike by chance.'}
        </p>
      )}
      {once && once.groups.length > 0 && (
        <div className="row looks-once">
          <button type="button" className="btn btn-sm btn-primary" disabled={storing} onClick={storeOnce}>
            {storing ? 'Comparing…' : `Keep in every folder, store once · frees ${formatBytes(once.bytes)}`}
          </button>
          <span className="faint">
            Every copy that isn't marked stays in its folder, with its own tags, heart and note, but the file is stored only once. (Saving a rotation then
            turns it in all of them.) The files are compared byte for byte first.
          </span>
        </div>
      )}
      {groups && !groups.length && !busy && (
        <div className="dropzone">
          <b>No look-alikes {props.only ? 'among these' : props.folder != null ? 'in this folder' : 'found'}</b>
          <span className="muted">{level !== 'loose' ? 'Try “Loose” to catch more.' : 'Nothing looks alike, even with loose matching.'}</span>
        </div>
      )}

      {groups?.map((g) => (
        <section key={g[0].id} className="look-group" aria-label={`${g.length} look-alikes`}>
          <div className="look-row">
            {g.map((it, k) => {
              const on = props.marked.has(it.id);
              const at = it.folderId == null ? NO_FOLDER : props.folderNameOf(it.folderId) ?? '';
              return (
                <button key={it.id} type="button" className={`look-tile${on ? ' marked' : ''}`} aria-pressed={on}
                  title={`${it.name} · ${at} · ${it.width && it.height ? `${it.width}×${it.height} · ` : ''}${formatBytes(it.size)}${on ? ' · marked for the trash' : ''}`}
                  onClick={() => toggle(it.id)} onDoubleClick={() => props.onOpen(g, it.id)}>
                  {it.thumb === 'ok' ? <img src={thumbUrl(it.id)} alt="" loading="lazy" draggable={false} /> : <span className="tile-msg">{it.name}</span>}
                  {k === 0 && <span className="look-best" title="The best one">★</span>}
                  {it.favourite && <span className="look-fav" aria-label="Favourite">♥</span>}
                  {on && <span className="look-mark">Trash</span>}
                  <span className="look-meta"><span className="look-at">{at}</span>{it.width && it.height ? `${it.width}×${it.height}` : it.kind} · {formatBytes(it.size)}</span>
                </button>
              );
            })}
          </div>
        </section>
      ))}
    </div>
  );
}
