// Wi-Fi transfer with the phone: the words and small sums the window shows
// (pure, so they can be tested). The shared state lives in transfer.ts.

import type { TransferCopiesDone, TransferDone, TransferProgress } from './apitypes';
import { PHONE_HINT } from './kinds';

const many = (n: number, one: string, more = `${one}s`) => `${n.toLocaleString('en-US')} ${n === 1 ? one : more}`;

/** "004217" → "004 217" (anything else as it is). */
export function formatCode(code: string | null | undefined): string {
  const c = (code ?? '').replace(/\s+/g, '');
  return /^\d{6}$/.test(c) ? `${c.slice(0, 3)} ${c.slice(3)}` : c;
}

/** Time left in the pairing window as "1:42" (0:00 once it has run out). */
export function countdown(expiresAt: number, now: number): string {
  const s = Math.max(0, Math.ceil((expiresAt - now) / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}

/** The job's label: "Sending to phone" / "Receiving from phone". */
export const progressLabel = (dir: TransferProgress['dir']) => (dir === 'send' ? 'Sending to phone' : 'Receiving from phone');

/** Short progress for the title bar: "Sending to phone 3/10". */
export function progressText(p: TransferProgress): string {
  return `${progressLabel(p.dir)}${p.total > 0 ? ` ${p.done}/${p.total}` : ''}`;
}

/** 0…1 by bytes when known, else by items. */
export function progressFraction(p: TransferProgress): number | undefined {
  if (p.totalBytes > 0) return Math.max(0, Math.min(1, p.bytes / p.totalBytes));
  if (p.total > 0) return Math.max(0, Math.min(1, p.done / p.total));
  return undefined;
}

/** A message: how it shows (say()), and a short one without any names (notifications stay readable on the lock screen). */
export interface DoneText {
  text: string;
  kind: 'note' | 'done' | 'problem';
  short: string;
}

/** Only numbers: "12 items arrived from your phone, 2 failed". */
function shortDone(d: TransferDone): string {
  let s = d.dir === 'receive'
    ? d.done > 0 ? `${many(d.done, 'item')} arrived from your phone` : 'Nothing new arrived from your phone'
    : d.done > 0 ? `${many(d.done, 'item')} sent to your phone` : 'Nothing was sent to your phone';
  if (d.failed.length) s += `, ${d.failed.length.toLocaleString('en-US')} failed`;
  if (d.waiting) s += `, ${d.waiting.toLocaleString('en-US')} waiting for it`;
  else if (d.stopped) s += ', stopped';
  return s;
}

/** The message after a batch finished. Several failed files are told separately (`failedTitle`). */
export function doneMessage(d: TransferDone, phone: string | null): DoneText {
  const name = phone || 'your phone';
  const failed = d.failed.length === 1 ? 1 : 0;
  const extras: string[] = [];
  let text: string;
  if (d.dir === 'receive') {
    text = d.done > 0 ? `${many(d.done, 'item')} arrived from ${name} — in Received from phone` : `Nothing new arrived from ${name}`;
    if (d.have > 0) extras.push(`${d.have.toLocaleString('en-US')} you already had`);
    if (d.cant > 0) extras.push(`${d.cant.toLocaleString('en-US')} couldn't be taken`);
    if (failed > 0) extras.push(`${failed.toLocaleString('en-US')} failed`);
  } else {
    if (d.done > 0) text = `Sent ${many(d.done, 'item')} to ${name}`;
    else if (d.have > 0 && !d.cant && !failed) text = `${name[0].toUpperCase()}${name.slice(1)} already had ${d.have === 1 ? 'it' : `all ${d.have.toLocaleString('en-US')}`}`;
    else text = `Nothing was sent to ${name}`;
    if (d.have > 0 && (d.done > 0 || d.cant > 0 || failed > 0)) extras.push(`${d.have.toLocaleString('en-US')} it already had`);
    if (d.cant > 0) extras.push(`${d.cant.toLocaleString('en-US')} it can't take`);
    if (failed > 0) extras.push(`${failed.toLocaleString('en-US')} failed`);
  }
  if (extras.length) text += ` (${extras.join(', ')})`;
  if (failed === 1 && d.failed[0][1]) text += `. “${d.failed[0][0]}”: ${d.failed[0][1]}`;
  const end = (s: string) => { text += /[.!?]$/.test(text) ? ` ${s}` : `. ${s}`; };
  let kind: DoneText['kind'] = failed > 0 && d.done === 0 ? 'problem' : d.done > 0 ? 'done' : 'note';
  if (d.waiting) {
    // Not a problem: it carries on by itself.
    end(`The connection broke off: ${d.waiting === 1 ? '1 is left and goes' : `${d.waiting.toLocaleString('en-US')} are left and go`} by ${d.waiting === 1 ? 'itself' : 'themselves'} when the phone is back.`);
    kind = 'note';
  } else if (d.cancelled) {
    end(d.stopped ?? 'Stopped.');
    if (kind === 'problem') kind = 'note';
  } else if (d.stopped) {
    end(`Stopped: ${d.stopped}`);
    kind = 'problem';
  }
  return { text, kind, short: shortDone(d) };
}

/** The phone sends its files this many at a time: as long as a batch is full, more may follow. */
export const FULL_BATCH = 1000;
export const batchSize = (d: TransferDone) => d.done + d.have + d.cant + d.failed.length;

/** Two batches that followed each other, told as one. */
export function joinBatches(a: TransferDone, b: TransferDone): TransferDone {
  const none = (d: TransferDone) => !d.ids?.length;
  return {
    ...b,
    done: a.done + b.done, have: a.have + b.have, cant: a.cant + b.cant,
    failed: [...a.failed, ...b.failed],
    ids: [...(a.ids ?? []), ...(b.ids ?? [])],
    folder: none(b) ? a.folder : none(a) || a.folder === b.folder ? b.folder : b.landing ?? a.landing ?? null,
  };
}

/** "3 files didn’t arrive" (with a button that lists them). */
export const failedTitle = (dir: TransferDone['dir'], n: number) =>
  dir === 'receive' ? `${many(n, 'file')} didn’t arrive` : `${many(n, 'file')} ${n === 1 ? 'wasn’t' : 'weren’t'} sent`;

/** After viewable copies of received files were made: for the jobs list, and what went wrong (null: nothing). */
export function copiesMessage(d: TransferCopiesDone): { short: string; problem: string | null } {
  const made = `${many(d.made, 'viewable copy', 'viewable copies')} made`;
  const n = d.failed.length;
  // One entry can also be about the video tool itself.
  const problem = n === 0 ? null : n === 1 ? `“${d.failed[0][0]}”: ${d.failed[0][1]}` : `${many(n, 'viewable copy', 'viewable copies')} couldn’t be made. The originals are kept.`;
  return { short: d.stopped ? `${made}, stopped` : n ? `${made}, ${n.toLocaleString('en-US')} failed` : made, problem };
}

/** Said when something is sent while the phone is away. */
export const waitingText = (n: number) =>
  `${many(n, 'item')} ${n === 1 ? 'waits' : 'wait'} for your phone and ${n === 1 ? 'goes' : 'go'} as soon as it connects, also after this vault was locked and opened again. ${PHONE_HINT}.`;

/** The status line and the title bar while something waits: "34 waiting for your phone". */
export const waitingShort = (n: number) => `${n.toLocaleString('en-US')} waiting for your phone`;

/** "Paired on 8 Nov 2026" from seconds since 1970. */
export function pairedOn(pairedAt: number): string {
  const d = new Date(pairedAt * 1000);
  return `Paired on ${d.toLocaleDateString('en-GB', { day: 'numeric', month: 'short', year: 'numeric' })}`;
}
