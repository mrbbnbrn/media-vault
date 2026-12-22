// What the face scan says about itself: in the activity ring, on the People
// page, in the Sort window and when it is done. One place, so the same scan
// reads the same everywhere. Words only (tested): the numbers come from
// facescan.rs, the store and the buttons are in facescan.ts.

import type { FaceScan, FaceScanDone } from '../api';
import { formatLeft } from '../jobs';
import { plural } from '../undo';

const n = (x: number) => x.toLocaleString();

/** Asked for and still going: the numbers are about that part only. */
export const askedFor = (s: Pick<FaceScan, 'asked' | 'askedLeft'>) => s.asked > 0 && s.askedLeft > 0;

/** "“Holiday”", "the folder you chose", "the items you chose"; '' when nothing was asked for. */
export function scanPlace(s: Pick<FaceScan, 'folders' | 'singleItems'>, nameOf: (folder: number) => string | undefined): string {
  if (s.folders.length === 1 && !s.singleItems) {
    const name = nameOf(s.folders[0]);
    return name ? `“${name}”` : 'the folder you chose';
  }
  if (s.folders.length > 1 && !s.singleItems) return `${n(s.folders.length)} folders`;
  return s.folders.length || s.singleItems ? 'the items you chose' : '';
}

export interface ScanRow {
  label: string;
  done: number;
  total: number;
  /** "48 faces · graphics card". */
  detail: string;
  secondsLeft: number | null;
  /** It doesn't go on by itself right now: what the row says instead of the time. */
  held: string | null;
  /** Going, but slower or with rests: why. */
  slow: string | null;
}

/** How far the scan is, in words. */
export function scanRow(s: FaceScan, nameOf: (folder: number) => string | undefined): ScanRow {
  const asked = askedFor(s);
  const place = asked ? scanPlace(s, nameOf) : '';
  const left = asked ? s.askedLeft : s.waiting;
  const total = asked ? Math.max(s.asked, s.askedLeft) : s.done + s.waiting;
  const held =
    s.problem ? `stopped: ${s.problem}`
      : s.hold === 'paused' ? `paused · ${n(s.waiting)} left`
        : s.hold === 'pausedAll' ? `waits: background work is paused · ${n(s.waiting)} left`
          : s.hold === 'away' ? `starts when you're away · ${n(s.waiting)} waiting`
            : null;
  const slow = s.hold === 'card' ? 'slower while 3D or an upscale uses the graphics card'
    : s.hold === 'video' ? 'slower while a video plays'
    : s.hold === 'showing' ? 'slower while this is showing'
      : s.hold === 'hands' ? 'rests while you use the app' : null;
  const device = s.device === 'gpu' ? 'graphics card' : s.device === 'cpu' ? 'processor' : '';
  return {
    label: held ? 'Face scan' : `Scanning faces${place ? ` in ${place}` : ''}`,
    done: Math.max(0, total - left),
    total,
    detail: [s.faces > 0 ? plural(s.faces, 'face') : '', s.failed > 0 ? `${n(s.failed)} couldn't be read` : '', device].filter(Boolean).join(' · '),
    secondsLeft: held ? null : s.secondsLeft,
    held,
    slow,
  };
}

/** The whole line: "Scanning faces in “Holiday” · 312 of 1,240 · 48 faces · graphics card · about 2 min left". */
export function scanLine(s: FaceScan, nameOf: (folder: number) => string | undefined): string {
  const r = scanRow(s, nameOf);
  if (r.held) return `${r.label} ${r.held}`;
  return [r.label, `${n(r.done)} of ${n(r.total)}`, r.detail, r.slow ?? '', formatLeft(r.secondsLeft)].filter(Boolean).join(' · ');
}

/** "Faces scanned: 1,237 items, 210 faces. 3 couldn't be read." (`place`: " in “Holiday”", left out of notifications.) */
export function doneText(d: FaceScanDone, place = ''): string {
  const read = d.items - d.failed;
  return `Faces scanned${place ? ` in ${place}` : ''}: ${plural(read, 'item')}, ${plural(d.faces, 'face')}.`
    + (d.failed ? ` ${n(d.failed)} couldn't be read.` : '');
}

/** After "Stop". */
export function stoppedText(left: number): string {
  return left
    ? `Face scan stopped: ${plural(left, 'item')} not scanned. “Scan for faces” carries on from here.`
    : 'Face scan stopped.';
}

/** After "Scan for faces": `queued` items now wait in `what` ("“Holiday”", "12 items"); a pause that was on is over. `someOff`: face search is off for some folders. */
export function askedText(queued: number, what: string, wasPaused: boolean, someOff = false): string {
  if (!queued && someOff) return `Nothing to scan${what ? ` in ${what}` : ''}: it was scanned already, or face search is off for its folder (right-click the folder → Faces).`;
  if (!queued) return what ? `Everything in ${what} has been scanned for faces already.` : 'Everything has been scanned for faces already.';
  return `Scanning ${plural(queued, 'item')}${what ? ` in ${what}` : ''} for faces.${wasPaused ? ' (Face scanning was paused; it is on again.)' : ''}`;
}

/** The app's own pass without the faces: pictures that still need a thumbnail or a fingerprint. */
export const thumbsLeft = (st: { left: number; facesLeft: number }) => Math.max(0, st.left - st.facesLeft);
