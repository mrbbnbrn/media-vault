// Settings → Free up space: everything that takes room in the vault folder on one
// page, biggest first, each with what is lost when it goes and one button. The
// buttons are the app's usual ways of deleting, with their usual questions;
// nothing here deletes in a way of its own. The sizes are worked out in the
// background and come all at once, so no row moves under the mouse.

import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import {
  api, onEvent, type AppConfig, type CacheInfo, type DataInfo, type DerivedStats, type Stats, type StorageDone, type StorageInfo, type StorageTask, type Strays,
} from '../api';
import { onSavedChange } from '../derived';
import { openLibraryView } from '../folderlink';
import { beginJob, endJob, jobList, storageLabel, useJobs } from '../jobs';
import { say } from '../messages';
import { count, errText } from '../text';
import { openSettings } from '../settingslink';
import { formatBytes } from '../theme';
import { clearUndo, plural } from '../undo';
import { ErrorBox } from './Chrome';
import { Delete3DData } from './Delete3DData';
import { ConfirmDialog } from './Dialogs';
import { DeleteVideo3D } from './Prepare3D';
import { StraysDialog } from './SaveGuard';

export interface SpaceSizes {
  stats?: Stats;
  storage?: StorageInfo;
  cache?: CacheInfo;
  data?: DataInfo;
  maps?: DerivedStats;
  strays?: Strays;
  oldModels?: number;
}

type RowId = 'files' | 'trash' | 'unused' | 'previews' | 'thumbs' | 'maps' | 'tracks' | 'backups' | 'faces' | 'smart' | 'models' | 'strays';

export interface SpaceRow {
  id: RowId;
  title: string;
  bytes: number;
  /** What it is, and what is lost when it goes. */
  desc: string;
  button: string;
}

/** The rows with something in them, biggest first (a size that couldn't be worked out has no row). */
export function spaceRows(s: SpaceSizes, makesPreviews: boolean): SpaceRow[] {
  const rows: SpaceRow[] = [];
  const add = (id: RowId, bytes: number | undefined, title: string, desc: string, button: string) => {
    if (bytes && bytes > 0) rows.push({ id, title, bytes, desc, button });
  };
  const { stats, storage, cache, data, maps, strays, oldModels } = s;
  add('files', stats?.bytes, `Your pictures, videos and files · ${count(stats?.items ?? 0)}`,
    'The originals. Only you can say what may go: Statistics shows the biggest folders and files, Look-alikes finds doubles. What you delete waits in the trash for 30 days.', 'Show what is big');
  add('trash', stats?.trashBytes, `Trash · ${plural(stats?.trashItems ?? 0, 'item')}`,
    'What you deleted in the last 30 days. Once the trash is empty, it can’t be brought back.', 'Empty trash…');
  add('unused', storage?.reclaimableBytes, 'Unused space inside the vault’s files',
    'Nothing is lost: this is room left by what was deleted or replaced. What is still used is copied into fresh files, a few GB at a time, then the old ones go. Needs a little free space on the drive. The app also does it by itself: a lot of it at once, the rest while nobody is at the PC.', 'Give it back');
  add('tracks', maps?.trackBytes, `3D of videos and GIFs · ${count(maps?.trackCount ?? 0)}`,
    'They play without 3D until you prepare them again, which takes as long as the first time.', 'Delete…');
  add('maps', maps && maps.depthBytes + maps.outlineBytes + (maps.layerBytes ?? 0), `3D of pictures · ${plural(Math.max(maps?.depthCount ?? 0, maps?.outlineCount ?? 0), 'picture')}`,
    'Worked out again when a picture is shown in 3D; the first time then takes a moment longer. You choose which models and pictures.', 'Choose…');
  add('previews', cache?.previewBytes, `Preview clips · ${count(cache?.previews ?? 0)}`,
    makesPreviews
      ? 'The small silent clips that play in the library. They are made again in the background: to keep the space free, turn off “Make preview clips” in Background work first.'
      : 'The small silent clips that play in the library. Without them, the library plays the videos themselves.', 'Delete…');
  add('thumbs', cache && cache.thumbBytes + (cache.pageBytes ?? 0), `Thumbnails · ${count(cache?.thumbs ?? 0)}`,
    'The library can’t show your items without them, so they are made again in the background: this helps only for a while.', 'Delete…');
  add('backups', data?.backupBytes, `Older copies of the library · ${count(data?.backups ?? 0)}`,
    'Earlier copies of your folders, tags and people, for when the library gets damaged. Better kept. Your files are not in them, and a new copy is made with the next change.', 'Delete…');
  add('faces', data?.faceBytes, `Face recognition · ${plural(data?.faces ?? 0, 'face')}`,
    'Every face found, and every answer about who it is. Person folders and the pictures in them stay. Scanning again finds the faces again, not your answers.', 'Delete…');
  add('smart', data?.clipItems ? data.clipBytes : 0, `Left over from smart search · ${plural(data?.clipItems ?? 0, 'item')}`,
    'Nothing is lost: smart search is no longer part of the app, and nothing uses this.', 'Delete…');
  add('models', oldModels, 'Smart search’s files in the app’s folder',
    'Nothing is lost: smart search is no longer part of the app, and nothing uses these. They are next to MediaVault.exe (folder “models”), not in this vault.', 'Delete…');
  // (Shown without a size too: items whose file is gone stand in the way of giving space back.)
  if (strays && strays.count > 0) {
    rows.push({ id: 'strays', bytes: strays.bytes, title: `Files without a place in the library · ${count(strays.count)}`, button: 'Choose…',
      desc: 'Left behind when the app was closed the hard way, or by an older library that was put back. They can be put in a folder to look through; nothing is deleted here.' });
  } else if (strays && strays.missing > 0) {
    rows.push({ id: 'strays', bytes: 0, title: `Items without their file · ${count(strays.missing)}`, button: 'Choose…',
      desc: 'They were deleted for good after the library that was put back had been saved. Moved to the trash, they no longer stand in the way of giving space back.' });
  }
  return rows.sort((a, b) => b.bytes - a.bytes);
}

/** Everything's size, asked for side by side. What can't be worked out is left out (`failed`). */
export async function loadSizes(): Promise<{ sizes: SpaceSizes; failed: string | null }> {
  const sizes: SpaceSizes = {};
  let failed: string | null = null;
  const get = <K extends keyof SpaceSizes>(k: K, p: Promise<SpaceSizes[K]>) => p.then((v) => void (sizes[k] = v), (e) => void (failed ??= errText(e)));
  await Promise.all([
    get('stats', api.stats()), get('storage', api.storageInfo()), get('cache', api.cacheInfo()), get('data', api.dataInfo()), get('maps', api.derivedStats()), get('strays', api.straysInfo()), get('oldModels', api.oldModels()),
  ]);
  return { sizes, failed };
}

/** Starts a storage task; it shows in the jobs ring (giving space back can be stopped there). */
export async function startStorage(task: StorageTask): Promise<void> {
  if (jobList().some((j) => j.id === 'storage' && !j.endedAt)) throw new Error('Something is tidying the storage already. Try again when it is done.');
  // (First: a quick one is done before the answer is back.)
  beginJob({ id: 'storage', label: storageLabel(task), long: true, ...(task === 'reclaim' ? { cancel: () => void api.cancelTask('storage').catch(() => {}), cancelLabel: 'Stop' } : {}) });
  try {
    await api.storageTask(task);
  } catch (e) {
    endJob('storage', { failed: true });
    throw e;
  }
}

export function FreeSpaceSection({ cfg }: { cfg: AppConfig }) {
  const [got, setGot] = useState<{ sizes: SpaceSizes; failed: string | null } | null>(null);
  const [ask, setAsk] = useState<RowId | null>(null);
  /** "Delete the library backups": the one from before an upgrade as well. */
  const [wayBackToo, setWayBackToo] = useState(false);
  const [done, setDone] = useState<StorageDone | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const live = useRef(true);
  const load = useCallback(() => loadSizes().then((g) => live.current && setGot(g)), []);
  const busy = useJobs().find((j) => j.id === 'storage' && !j.endedAt);
  useEffect(() => {
    live.current = true;
    void load();
    // (Saved 3D changes one picture at a time while it is being prepared.)
    let soon: ReturnType<typeof setTimeout> | null = null;
    const offSaved = onSavedChange(() => {
      soon ??= setTimeout(() => {
        soon = null;
        void load();
      }, 5000);
    });
    const offDone = onEvent<StorageDone>('storage-done', (d) => {
      setDone(d);
      void load();
    });
    return () => {
      live.current = false;
      if (soon) clearTimeout(soon);
      offSaved();
      void offDone.then((u) => u());
    };
  }, [load]);

  const run = async (task: StorageTask) => {
    setErr(null);
    setDone(null);
    try {
      await startStorage(task);
    } catch (e) {
      setErr(errText(e));
    }
  };
  const press = (id: RowId) => {
    if (id === 'files') openLibraryView({ kind: 'stats' });
    else if (id === 'unused') void run('reclaim');
    else {
      setWayBackToo(false);
      setAsk(id);
    }
  };
  const s = got?.sizes ?? {};
  const rows = spaceRows(s, cfg.makePreviews !== false);
  const close = () => setAsk(null);
  /** After one of the usual questions was answered with yes. */
  const question = (title: string, confirm: string, act: () => Promise<unknown>, text: ReactNode) => (
    <ConfirmDialog title={title} confirm={confirm} danger onClose={close} onConfirm={async () => { await act(); await load(); }}>{text}</ConfirmDialog>
  );
  const bytesOf = (id: RowId) => formatBytes(rows.find((r) => r.id === id)?.bytes ?? 0);

  return (
    <section className="section">
      <h2>Free up space</h2>
      <p className="muted" style={{ margin: 0, lineHeight: 1.6 }}>
        What takes the room in this vault, biggest first. Every button asks before anything is deleted.
      </p>
      <p className="faint" style={{ margin: 0 }}>{!got ? 'Working out the sizes…' : s.storage ? <>The whole vault folder: <b>{formatBytes(s.storage.totalBytes)}</b></> : null}</p>
      <ErrorBox error={err} />
      {busy && (
        <div className="info row-between">
          <span>{busy.label}… {busy.total ? `${count(busy.done)} of ${count(busy.total)}` : 'You can go on using the app.'}</span>
          {busy.cancel && <button type="button" className="btn btn-sm" onClick={busy.cancel}>Stop</button>}
        </div>
      )}
      {done && !busy && <div className={done.ok ? 'info' : 'error'}>{done.message}</div>}
      {rows.map((r) => (
        <div key={r.id} className="setting" data-space={r.id}>
          <div className="text">
            <span className="title">{r.title}</span>
            <span className="desc">{r.desc}</span>
          </div>
          <b className="space-size">{r.bytes > 0 && formatBytes(r.bytes)}</b>
          <span className="space-act">
            <button type="button" className="btn" disabled={!!busy && r.id !== 'files'} onClick={() => press(r.id)}>{r.button}</button>
            {r.id === 'files' && <button type="button" className="link" onClick={() => openLibraryView({ kind: 'lookalikes', folder: null })}>Look-alikes</button>}
            {r.id === 'unused' && <button type="button" className="link" title="Settings → Background work" onClick={() => openSettings('background')}>By itself…</button>}
          </span>
        </div>
      ))}
      {got?.failed && <p className="faint" style={{ margin: 0 }}>Some sizes couldn't be worked out: {got.failed}</p>}

      {ask === 'trash' && question('Empty the trash?', 'Empty trash', async () => {
        await api.emptyTrash();
        clearUndo();
        say(`The trash is empty (${bytesOf('trash')}).`, 'done');
      }, <>Everything in the trash ({plural(s.stats?.trashItems ?? 0, 'item')}, {bytesOf('trash')}) is removed for good.</>)}
      {ask === 'previews' && question('Delete all preview clips?', 'Delete', () => run('deletePreviews'),
        <>{count(s.cache?.previews ?? 0)} preview clips ({bytesOf('previews')}) are deleted and the space is given back. Your files are not touched.</>)}
      {ask === 'thumbs' && question('Delete all thumbnails?', 'Delete', () => run('deleteThumbs'),
        <>{count(s.cache?.thumbs ?? 0)} thumbnails ({bytesOf('thumbs')}) are deleted and the space is given back. Your files are not touched.</>)}
      {ask === 'backups' && question('Delete the library backups?', 'Delete', async () => say(await api.deleteData(wayBackToo ? 'backupsAndWayBack' : 'backups'), 'done'),
        <>
          The earlier copies of the library are deleted ({bytesOf('backups')} in all). Your current library is not affected.
          {s.data?.wayBackAt != null && (
            <label className="check" style={{ marginTop: 12 }}>
              <input type="checkbox" checked={wayBackToo} onChange={(e) => setWayBackToo(e.target.checked)} />
              <span>
                Also the copy from before the app’s update on {new Date(s.data.wayBackAt).toLocaleDateString()} ({formatBytes(s.data.wayBackBytes ?? 0)}).
                It is the only way back to an older version of the app, and goes by itself after some weeks.
              </span>
            </label>
          )}
        </>)}
      {ask === 'faces' && question('Delete face recognition data?', 'Delete', async () => say(await api.deleteData('faces'), 'done'),
        <>{count(s.data?.faces ?? 0)} faces ({bytesOf('faces')}) and your answers about them are deleted. This can't be undone, but scanning again finds the faces again.</>)}
      {ask === 'smart' && question('Delete all smart search data?', 'Delete', async () => {
        const mb = (await api.smartDataDelete()) / 1e6;
        say(`Deleted smart search data (${mb >= 0.1 ? mb.toFixed(1) : 'less than 0.1'} MB freed).`, 'done');
      }, <>The saved analysis of every picture is removed from the library. Your pictures are not touched. Library backups made before keep their copy until they are replaced or deleted.</>)}
      {ask === 'models' && question('Delete smart search’s files?', 'Delete', async () => say(`${formatBytes(await api.oldModelsDelete())} deleted.`, 'done'),
        <>The files smart search left in the app’s folder ({bytesOf('models')}) are deleted. Anything else in that folder stays.</>)}
      {ask === 'tracks' && <DeleteVideo3D count={s.maps?.trackCount ?? 0} bytes={s.maps?.trackBytes ?? 0} onClose={close} onDone={(text) => { say(text, 'done'); void load(); }} />}
      {ask === 'maps' && (
        <Delete3DData what="the whole vault" folders={[]} ids={[]} filters={[{ kinds: ['image'] }]} onClose={close} onDone={(text) => { say(text, 'done'); void load(); }} />
      )}
      {ask === 'strays' && s.strays && <StraysDialog found={s.strays} onClose={() => { close(); void load(); }} />}
    </section>
  );
}
