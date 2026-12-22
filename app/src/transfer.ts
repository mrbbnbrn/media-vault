// Wi-Fi transfer with the phone: one shared state for the whole window (the
// Phone transfer settings page, the "Send to phone" menu entries, the title
// bar's "Phone connected" mark). It keeps the latest status and progress from
// the backend's events; progress also shows in the background-jobs ring
// (jobs.ts), and a short message says what arrived or was sent.

import { useEffect, useSyncExternalStore } from 'react';
import { api, onEvent, type TransferDone, type TransferProgress, type TransferStatus } from './api';
import type { TransferCopies, TransferCopiesDone } from './apitypes';
import { sortArrived, tagArrived } from './arrived';
import { openFolder } from './folderlink';
import { endJob, updateJob } from './jobs';
import { doublesText, PHONE_HINT, phoneSkippedText } from './kinds';
import { say } from './messages';
import { errText } from './text';
import { batchSize, copiesMessage, doneMessage, failedTitle, FULL_BATCH, joinBatches, progressFraction, progressLabel, waitingText } from './transferlogic';

export interface TransferState {
  /** null until the backend answered the first time. */
  status: TransferStatus | null;
  /** The running batch, if any. */
  progress: TransferProgress | null;
}

/** Only what the menus need. */
export interface PhoneLink {
  /** A phone is paired with this vault. */
  paired: boolean;
  /** The connected phone's name. */
  connected: string | null;
}

/** Files that didn't make it, for the list window. */
export interface TransferFailures {
  title: string;
  /** (name, why) */
  files: [string, string][];
}

let state: TransferState = { status: null, progress: null };
let link: PhoneLink = { paired: false, connected: null };
let failures: TransferFailures | null = null;
const subs = new Set<() => void>();
const changed = () => subs.forEach((f) => f());
const set = (patch: Partial<TransferState>) => {
  state = { ...state, ...patch };
  const next = { paired: !!state.status?.peers.length, connected: state.status?.connected ?? null };
  // The same object while nothing changed, so a running transfer doesn't redraw the library.
  if (next.paired !== link.paired || next.connected !== link.connected) link = next;
  changed();
};
const subscribe = (f: () => void) => {
  subs.add(f);
  return () => subs.delete(f);
};

/** Who wants to hear when received items are in the library (the library reloads). */
const arrivedListeners = new Set<() => void>();
export function onTransferArrived(f: () => void): () => void {
  arrivedListeners.add(f);
  return () => arrivedListeners.delete(f);
}
const arrived = () => arrivedListeners.forEach((f) => f());

/** The phone's name for messages: the connected one, else the only paired one. */
function phoneName(): string | null {
  const s = state.status;
  return s?.connected ?? (s?.peers.length === 1 ? s.peers[0].name : null);
}

/** The list of files that failed, behind "Show which" (null closes it). */
export function showFailures(f: TransferFailures | null) {
  failures = f;
  changed();
}
export const useFailures = (): TransferFailures | null => useSyncExternalStore(subscribe, () => failures);

// A big send from the phone comes as several batches: full ones are kept here until the last one
// is in (or nothing more came for a while), and told as one.
let batches: TransferDone | null = null;
let batchTimer: ReturnType<typeof setTimeout> | null = null;
const NEXT_BATCH_MS = 8000;

function tellBatches() {
  if (batchTimer) clearTimeout(batchTimer);
  batchTimer = null;
  const all = batches;
  batches = null;
  if (all) finished(all);
}

function batchDone(d: TransferDone) {
  if (d.dir !== 'receive') return finished(d);
  batches = batches ? joinBatches(batches, d) : d;
  if (d.locked || d.stopped || batchSize(d) < FULL_BATCH) return tellBatches();
  if (batchTimer) clearTimeout(batchTimer);
  batchTimer = setTimeout(tellBatches, NEXT_BATCH_MS);
}

/** The next batch is on its way: goes on where the ones before ended. */
function withBatches(p: TransferProgress): TransferProgress {
  if (p.dir !== 'receive' || !batches) return p;
  if (batchTimer) clearTimeout(batchTimer);
  batchTimer = null;
  const before = batchSize(batches);
  // (The bytes of the batches before aren't known here: it counts files.)
  return { ...p, done: before + p.done, total: before + p.total, totalBytes: 0 };
}

function finished(d: TransferDone) {
  set({ progress: state.progress?.dir === d.dir ? null : state.progress });
  const m = doneMessage(d, phoneName());
  endJob(`transfer-${d.dir}`, { failed: m.kind === 'problem', summary: m.short });
  if (d.locked) return; // nothing about the vault shows any more
  const folder = d.folder;
  const ids = d.dir === 'receive' ? d.ids ?? [] : [];
  say(m.text, m.kind, [
    ...(d.dir === 'receive' && d.done > 0 && folder != null ? [{ label: 'Open folder', run: () => openFolder(folder) }] : []),
    ...(ids.length ? [{ label: ids.length === 1 ? 'Tag it…' : 'Tag them…', run: () => tagArrived(ids) }, { label: 'Quick sort…', run: () => sortArrived(ids) }] : []),
  ]);
  if (d.failed.length > 1) {
    const title = failedTitle(d.dir, d.failed.length);
    say(title, 'problem', { label: 'Show which', run: () => showFailures({ title, files: d.failed }) });
  }
}

let listening = false;
/** The library was last told about new copies (they come one by one). */
let copiesTold = 0;

/** Listen to the backend's transfer events (once) and ask for the status. */
export function listenForTransfer() {
  if (!listening) {
    listening = true;
    onEvent<TransferStatus>('transfer-status', (s) => set({ status: s, progress: s.busy ? state.progress : null }));
    onEvent<TransferProgress>('transfer-progress', (step) => {
      const p = withBatches(step);
      set({ progress: p });
      updateJob(`transfer-${p.dir}`, { done: p.done, total: p.total, fraction: progressFraction(p), detail: p.current || undefined }, {
        label: progressLabel(p.dir), unit: 'items', long: true, cancel: () => void api.transferCancel().catch(() => {}), cancelLabel: 'Stop',
      });
    });
    // Every few seconds while a batch runs, and once all of it is there.
    onEvent('transfer-arrived', arrived);
    onEvent<TransferDone>('transfer-done', batchDone);
    onEvent<TransferCopies>('transfer-copies', (p) => {
      updateJob('transfer-copies', { done: p.done, total: p.total }, {
        label: 'Making viewable copies', unit: 'items', long: true, cancel: () => void api.transferCopiesStop().catch(() => {}), cancelLabel: 'Stop',
      });
      if (p.done === 0) copiesTold = Date.now();
      else if (Date.now() - copiesTold > 10_000) {
        copiesTold = Date.now();
        arrived();
      }
    });
    onEvent<TransferCopiesDone>('transfer-copies-done', (d) => {
      const m = copiesMessage(d);
      endJob('transfer-copies', { failed: d.made === 0 && d.failed.length > 0, summary: m.short });
      if (d.made > 0) arrived();
      if (m.problem) {
        const title = m.problem;
        say(title, 'problem', d.failed.length > 1 ? { label: 'Show which', run: () => showFailures({ title, files: d.failed }) } : undefined);
      }
    });
  }
  refreshTransfer();
}

/** Ask the backend for the status again (after unlocking, or when a page opens). */
export function refreshTransfer() {
  api.transferStatus().then((s) => set({ status: s }), () => {});
}

/** Forget everything (the vault was locked: it stops listening). */
export function clearTransfer() {
  failures = null;
  if (batchTimer) clearTimeout(batchTimer);
  batchTimer = batches = null;
  set({ status: null, progress: null });
}

/** The shared transfer state (starts listening the first time). Changes a few times a second while something is sent or received. */
export function useTransfer(): TransferState {
  useEffect(() => listenForTransfer(), []);
  return useSyncExternalStore(subscribe, () => state);
}

/** Whether a phone is paired and here: changes only when that changes, not with every step of a transfer. */
export const phoneLink = (): PhoneLink => link;
export function usePhoneLink(): PhoneLink {
  useEffect(() => listenForTransfer(), []);
  return useSyncExternalStore(subscribe, phoneLink);
}

/** The "Send to phone" menu entries' hint and tooltip. */
export const sendHint = (l: PhoneLink) => l.connected ?? 'goes when your phone connects';
export const sendTitle = (l: PhoneLink) =>
  l.connected ? `Send to ${l.connected} over Wi-Fi (pictures, GIFs and videos)` : `Your phone isn't connected: they go as soon as it is. ${PHONE_HINT}.`;

/** "Send to phone": now, or as soon as the phone is there. Says what happens; never throws. */
export async function sendToPhone(media: number[], folders: number[]): Promise<void> {
  try {
    const r = await api.transferSend(media, folders);
    if (!r.items) say('There is nothing in there to send.');
    else if (r.waiting) say(waitingText(r.items), 'note', { label: "Don't send", run: () => void api.transferCancel().catch(() => {}) });
    if (r.skipped) say(phoneSkippedText(r.skipped));
    if (r.doubles) say(doublesText(r.doubles));
  } catch (e) {
    say(errText(e), 'problem');
  }
}
