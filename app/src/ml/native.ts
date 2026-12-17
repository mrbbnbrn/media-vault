// The app's own analysis pass (analyse.rs): each picture it can read is
// decrypted and decoded once, in memory, for its thumbnail, look-alike
// fingerprint and faces, on all cores but one (faces on the graphics card
// when possible). This starts it while
// a vault is open, shows its progress in the activity ring and tells the
// grids and pages when something is ready. The window's own loops only do
// what it can't (videos, other picture formats).

import { api, inTauri, onEvent, type AnalyseStatus, type FaceScanDone } from '../api';
import { tellBackendAgain } from '../bgpace';
import { openSortAll, openUnreadable } from '../facesort';
import { beginJob, endJob, updateJob } from '../jobs';
import { thumbMade } from '../media';
import { say, type MessageAction } from '../messages';
import { faceScanAway, faceScanPaused, noteFaceProgress, noteFaceScan, noteFaceScanDone, onFaceScanPaused, scanFolderName } from './facescan';
import { doneText, scanPlace, thumbsLeft } from './scanprogress';
import { noteFingerprintProgress } from '../fingerprint';

const JOB = 'analyse';
const options = () => ({ facesPaused: faceScanPaused(), facesAway: faceScanAway() });
let running = false;

/** A scan is done: the ring keeps the numbers; what you asked for is said, with what to do next. */
function scanDone(d: FaceScanDone) {
  noteFaceScanDone(d);
  // One picture (the viewer's "Find faces again") is answered where it was asked.
  if (!d.asked || (d.singleItems && d.items <= 1)) return;
  const place = scanPlace(d, scanFolderName);
  const folder = d.folders.length === 1 && !d.singleItems ? d.folders[0] : null;
  const next: MessageAction[] = [];
  if (d.failed) next.push({ label: "Show what couldn't be read", run: () => openUnreadable({ folder, label: folder != null ? place : 'all your pictures' }) });
  if (d.faces && folder != null) next.push({ label: 'Sort into person folders…', run: () => openSortAll(true, { folder, label: place }) });
  say(doneText(d, place), 'done', next);
}

/** Runs while a vault is open; stops itself when it locks. */
export function startNativeAnalyser(): () => void {
  if (!inTauri || running) return () => {};
  running = true;
  // (The backend forgot how the window is used when the last vault locked.)
  tellBackendAgain();
  let stopped = false;
  let active = false;
  let base = 0;
  let last: AnalyseStatus | null = null;
  let wake: (() => void) | null = null;
  // Batches of new thumbnails (a single id from older builds).
  const offThumb = onEvent<number | number[]>('analyse-thumb', (ids) => (Array.isArray(ids) ? ids : [ids]).forEach((id) => thumbMade(id)));
  const sleep = (ms: number) =>
    new Promise<void>((r) => {
      const t = setTimeout(r, ms);
      wake = () => {
        clearTimeout(t);
        r();
      };
    });
  const finish = () => {
    if (!active) return;
    active = false;
    endJob(JOB, { summary: 'Thumbnails prepared' });
  };
  const made = (st: AnalyseStatus) => Math.max(st.thumbs, st.prints);
  /** Show where the pass is; false once it has stopped. */
  const show = (st: AnalyseStatus): boolean => {
    noteFaceScan(st.scan);
    if (!st.running) return false;
    const prev = last;
    last = st;
    const left = thumbsLeft(st);
    if (left > 0) {
      if (!active) {
        active = true;
        base = made(st);
        beginJob({ id: JOB, label: 'Preparing thumbnails', unit: 'items', total: left, long: false, quiet: true });
      } else {
        updateJob(JOB, { done: made(st) - base, total: made(st) - base + left });
      }
    } else {
      finish();
    }
    // Pages showing counts refresh when their part moved on.
    if (prev) {
      if (st.thumbs !== prev.thumbs || st.prints !== prev.prints) noteFingerprintProgress();
      if (st.faces !== prev.faces) noteFaceProgress();
    }
    return true;
  };
  // Paused, carried on, or "only when I'm away" (the answer says how the scan is now).
  const offPause = onFaceScanPaused(() => {
    if (running) api.analyseStart(options()).then((st) => !stopped && show(st)).catch(() => {});
  });
  // The pass tells after every round; asking is only in case an event was missed.
  const offStatus = onEvent<AnalyseStatus>('analyse-status', (st) => {
    if (stopped) return;
    if (!show(st)) wake?.();
  });
  const offDone = onEvent<FaceScanDone>('faces-scan-done', (d) => {
    if (!stopped) scanDone(d);
  });
  (async () => {
    try {
      await api.analyseStart(options());
    } catch {
      running = false;
      return;
    }
    while (!stopped) {
      let st: AnalyseStatus;
      try {
        st = await api.analyseStatus();
      } catch {
        break; // locked
      }
      if (stopped || !show(st)) break;
      await sleep(30_000);
    }
    finish();
    running = false;
  })();
  return () => {
    stopped = true;
    running = false;
    offThumb.then((u) => u());
    offStatus.then((u) => u());
    offDone.then((u) => u());
    offPause();
    wake?.();
    finish();
  };
}
