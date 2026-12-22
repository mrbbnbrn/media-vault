// Long jobs you started (import, export, sharing, sending to and receiving from
// the phone, converting, encrypting, checking, storage work, preparing 3D data,
// copying, the second copy) keep the vault open: the idle auto-lock
// only counted the mouse and keyboard, so walking away from a big import locked
// the vault halfway and stopped it. While one runs, the app tells the backend
// it is in use. Locking by hand while one runs asks first (requestLock), and so
// does closing the window (closing.rs, which hears here whether one runs). The
// computer doesn't go to sleep by itself while one runs either (userbusy.rs
// `keep_awake`; the screen may turn off).

import { api } from './api';
import { runsOnItsOwn } from './asked3d';
import { backgroundPaused, onBackgroundPause } from './bgpace';
import { jobList, onJobs, type Job } from './jobs';
import { lockVault } from './locking';
import { onVaultClosed } from './vaultclosed';

/** 3D preparing. */
const IN_3D = /^(video3d|prepare-3d)/;
/** The jobs that keep the vault open (by their id in jobs.ts), and what becomes of each when the vault closes. Background analysis isn't one. */
const LONG: [RegExp, string][] = [
  [/^import-/, "What's in already stays. The rest isn't added now: after the next unlock you can go on with it."],
  [/^transfer-copies/, "The copies made so far stay. The originals are in the vault; right-click one for “Make a viewable copy”."],
  [/^viewable/, "The copies made so far stay. The originals are in the vault; right-click one for “Make a viewable copy”."],
  [/^transfer-send/, 'What has arrived stays. The rest goes by itself when your phone connects the next time the vault is open.'],
  [/^transfer-/, 'What has arrived stays. Send the rest again later: what is already there is skipped.'],
  [/^export/, "The files written so far stay. The rest isn't written."],
  [/^share/, "The archive isn't finished, so it goes. Make it again later."],
  [/^convert/, "What's converted already stays. The rest isn't converted."],
  [/^animation/, "It isn't finished, so nothing is saved. Make it again later."],
  [/^copy/, "The copies made so far stay. The rest isn't copied."],
  [/^once/, "What shares one file already stays so. The rest isn't compared: choose it again later."],
  [/^check/, 'How far it got is kept: later you can go on from there.'],
  [/^second$/, 'What was copied stays. It goes on with the next update.'],
  [/^storage/, 'Nothing gets lost. What is not done yet can be started again later.'],
  [/^encryption/, 'Nothing gets lost. It goes on by itself the next time the vault is open.'],
  [IN_3D, "What's done stays. The rest goes on by itself the next time the vault is open."],
];

export interface LongJob {
  id: string;
  label: string;
  /** "1,240 of 5,000 files", as the jobs ring says it. */
  job: Job;
  /** What becomes of it when the vault closes now. */
  after: string;
}

/** What you started that is running now: locking or closing would stop it. (3D preparing that went on by itself after an unlock isn't in it.) */
export function longJobs(): LongJob[] {
  return jobList().flatMap((job) => {
    const after = job.endedAt || job.held || (IN_3D.test(job.id) && runsOnItsOwn()) ? undefined : LONG.find(([id]) => id.test(job.id))?.[1];
    return after ? [{ id: job.id, label: job.label, job, after }] : [];
  });
}

let timer: ReturnType<typeof setInterval> | null = null;

/** Started once by App: every half minute, a running long job counts as using the vault; and the backend knows when closing has to ask. */
export function startKeepOpen() {
  if (timer) return;
  timer = setInterval(() => {
    if (longJobs().length) api.reportActivity('input').catch(() => {});
  }, 30_000);
  watchForClose();
}

/** Something you started is getting on: the computer has to stay awake for it (3D preparing waits while background work is paused). */
const needsAwake = () => longJobs().some((j) => !(IN_3D.test(j.id) && backgroundPaused()));

/** Tells the backend (at once, and whenever it changes) whether something you started is running, and to keep the computer awake for it. Returns how to stop it. */
export function watchForClose(): () => void {
  // (Said at the start too: after a reload of the window it may still think that something runs.)
  let told: boolean | null = null;
  let awake: boolean | null = null;
  const tell = () => {
    const stay = needsAwake();
    if (stay !== awake) {
      awake = stay;
      api.keepAwake(stay).catch(() => {
        awake = null;
      });
    }
    const now = longJobs().length > 0;
    if (now === told) return;
    told = now;
    api.closeWork(now).catch(() => {
      told = null;
    });
  };
  tell();
  const offs = [onJobs(tell), onVaultClosed(tell), onBackgroundPause(tell)];
  return () => offs.forEach((o) => o());
}

let ask: (() => void) | null = null;

/** Set by App: shows "Lock while this is running?" (RunningWork.tsx). */
export function setLockAsker(f: (() => void) | null) {
  ask = f;
}

/** The Lock buttons: lock at once, or ask first when a long job would stop. */
export function requestLock() {
  if (longJobs().length && ask) ask();
  else lockVault().catch(() => {});
}
