// Errors in the window go into diagnostics.log (diaglog.rs), a few a minute at
// most, so a broken window can be told from one that has died. Never anything
// typed: the watch that also noted key presses after a save is gone (a password
// typed right after it would have ended up in the log).

import { api } from './api';
import { errorText } from './components/ErrorBoundary';

let sent: number[] = [];
function noteError(what: string) {
  const now = Date.now();
  sent = sent.filter((t) => now - t < 60_000);
  if (sent.length >= 10) return;
  sent.push(now);
  void api.diagNote(`error: ${what.slice(0, 900)}`);
}

export function watchWindowErrors() {
  window.addEventListener('error', (e) => noteError(`${e.message} @${(e.filename ?? '').split('/').pop()}:${e.lineno}:${e.colno} | ${errorText(e.error)}`));
  window.addEventListener('unhandledrejection', (e) => noteError(`unhandled: ${errorText(e.reason)}`));
}
