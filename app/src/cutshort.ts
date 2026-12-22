// What a lock cut short is said after the next unlock (Win+L, sleep, the panic
// key…): nobody sees the message from while the PC was locked.
//
// An import that was cut short can go on: the vault itself remembers it
// (unfinished.rs), so also after the app was closed. It is offered once, in a
// quiet message; not at every unlock. Converting, copying and the like only
// say how far they came: that is remembered here, as counts, until then.

import { api, type UnfinishedImport } from './api';
import { goOnImport } from './arrived';
import { PROBLEM_MS } from './autodismiss';
import { countText, jobList } from './jobs';
import { say } from './messages';
import { count } from './text';

/** Once the library has shown. */
const AFTER_MS = 1500;
/** What doesn't go on by itself (imports have their offer, sending to the phone its own list). */
const STOPS = /^(convert|animation|copy|export|share)$/;

let cut: { vault: string; lines: string[] } | null = null;

/** The vault was locked by itself or in a hurry: note what was running (before the jobs are forgotten). By hand it was asked first. */
export function noteCutShort(vault: string | null) {
  const lines = jobList().filter((j) => !j.endedAt && STOPS.test(j.id)).map((j) => `${j.label} stopped when the vault was locked${j.total ? `: ${countText(j)} done` : ''}.`);
  cut = vault && lines.length ? { vault, lines } : null;
}

export function offerText(left: UnfinishedImport[]): string {
  if (left.length > 1) return `${count(left.length)} imports were cut short.`;
  const { done, total } = left[0];
  return total && done ? `An import was cut short: ${count(done)} of ${count(total)} files were done.` : 'An import was cut short before it got going.';
}

/** Says it all, and offers to go on with the imports. */
export async function tellCutShort(vault: string, gone: () => boolean = () => false): Promise<void> {
  const was = cut;
  cut = null;
  if (was?.vault === vault) was.lines.forEach((l) => say(l));
  const left = (await api.importsUnfinished()) ?? [];
  if (!left.length || gone()) return;
  const ids = left.map((u) => u.id);
  let answered = false;
  const forget = () => {
    if (!gone()) api.importsForget(ids).catch(() => {});
  };
  say(offerText(left), 'note', [
    { label: 'Go on', run: () => { answered = true; if (!gone()) goOnImport(left); } },
    { label: "Don't", run: () => { answered = true; forget(); } },
  ]);
  // Shown long enough to be seen: it isn't asked again.
  setTimeout(() => { if (!answered) forget(); }, PROBLEM_MS);
}

/** App, once the library has shown: returns how to call it off. */
export function startCutShort(vault: string): () => void {
  let stopped = false;
  const t = setTimeout(() => void tellCutShort(vault, () => stopped).catch((e) => console.warn('unfinished imports:', e)), AFTER_MS);
  return () => {
    stopped = true;
    clearTimeout(t);
  };
}
