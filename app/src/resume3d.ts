// 3D preparing that wasn't finished when the vault closed goes on by itself a while
// after the next unlock: what was asked for is kept in the vault (asked3d.ts). It
// waits until the library has shown and you have had a moment, then works as
// always, stepping aside while you use the window. While something that moves is being
// watched it doesn't begin at all. A message says so, with
// "Don't", and offers to keep the vault open and the computer awake until it is
// done (by itself it stops when the vault locks because you left). When the app stopped three times in a row with nothing done (a
// graphics card that brings it down, say), it only offers to go on.

import { api, type Item } from './api';
import { unseen, whileNobodyWatches } from './bgpace';
import { leftFromBefore, startOnItsOwn, startsSoFar, takeLeft, untilDone, type Asked3d } from './asked3d';
import { say } from './messages';
import { prepareInBackground, stopRebuild } from './prepare';
import type { Video3dChoices } from './trackformat';
import { plural } from './undo';
import { prepare3d, stopPrepare3d, type Want3d } from './video3d';

/** After the library has shown. */
const AFTER_MS = 20_000;
const MOST_TRIES = 3;

/** The videos and GIFs that are still there, by their choices. */
async function stillThere(left: Asked3d): Promise<{ c: Video3dChoices; items: Want3d[] }[]> {
  const groups = new Map<Video3dChoices, Want3d[]>();
  const all = [...left.videos];
  for (let i = 0; i < all.length; i += 20) {
    const some = await Promise.all(all.slice(i, i + 20).map(async ([id, c]): Promise<[Item | null, Video3dChoices]> => [await api.getItem(id).catch(() => null), c]));
    for (const [it, c] of some) {
      if (!it || it.deletedAt != null || (it.kind !== 'video' && it.kind !== 'gif')) continue;
      const g = groups.get(c) ?? [];
      g.push({ id: it.id, kind: it.kind, name: it.name, width: it.width, height: it.height, durationMs: it.durationMs });
      groups.set(c, g);
    }
  }
  return [...groups].map(([c, items]) => ({ c, items }));
}

/** "14 videos and GIFs, and the pictures of “Anna”". */
function whatText(videos: number, left: Asked3d): string {
  const p = left.pictures.map((r) => r.what);
  const pics = p.length === 1 ? `the pictures of ${p[0]}` : p.length ? `pictures from ${p.length} requests` : '';
  return [videos ? plural(videos, 'video or GIF', 'videos and GIFs') : '', pics].filter(Boolean).join(' and ');
}

/** Starts what is left from before (or offers to). */
export async function resumeLeft(gone: () => boolean = () => false): Promise<void> {
  const left = await leftFromBefore();
  if (!left || gone()) return;
  const videos = await stillThere(left);
  if (gone()) return;
  const n = videos.reduce((s, g) => s + g.items.filter((it) => left.videos.has(it.id)).length, 0);
  if (!n && !left.pictures.length) return takeLeft('forget');
  const go = () => {
    takeLeft('start');
    // (Without what was asked for again or stopped meanwhile.)
    for (const g of videos) prepare3d(g.items.filter((it) => left.videos.has(it.id)), g.c);
    for (const r of left.pictures) prepareInBackground(r);
  };
  const what = whatText(n, left);
  const starts = startsSoFar();
  if (starts >= MOST_TRIES) {
    say(`The app stopped ${starts} times while 3D preparing (${what}) had just gone on, so it isn't started by itself any more.`, 'problem', [
      { label: 'Try again', run: () => { if (!gone()) go(); } }, { label: 'Forget it', run: () => { if (!gone()) takeLeft('forget'); } },
    ]);
    return;
  }
  startOnItsOwn(go);
  say(`3D preparing goes on where it stopped: ${what}. It waits again when the vault locks by itself.`, 'note', [
    // (For the night: no auto-lock and no sleep until it is done.)
    { label: "Keep going until it's done", run: () => { if (!gone()) untilDone(); } },
    { label: "Don't", run: () => {
      if (gone()) return;
      stopPrepare3d();
      stopRebuild();
    } },
  ]);
}

/** App, once the library has shown: returns how to call it off. */
export function startResume3d(): () => void {
  let stopped = false;
  const t = setTimeout(() => {
    void whileNobodyWatches(() => stopped || unseen())
      .then(() => (stopped ? undefined : resumeLeft(() => stopped)))
      .catch((e) => console.warn('3D preparing could not go on:', e));
  }, AFTER_MS);
  return () => {
    stopped = true;
    clearTimeout(t);
  };
}
