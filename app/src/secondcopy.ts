// The second copy of the vault (second.rs): what is said about it anywhere in
// the app, and the words for its page in Settings (components/SecondCopy.tsx).

import { api, onEvent, type SecondCopy, type SecondDone, type SecondRunning, type SecondStatus } from './api';
import { say, type MessageAction } from './messages';
import { openSettings } from './settingslink';
import { errText } from './text';
import { formatBytes } from './theme';

const tell = (p: Promise<unknown>) => void p.catch((e) => say(errText(e), 'problem'));

/** The button beside a message of the backend. */
export function buttonFor(d: SecondDone): MessageAction | undefined {
  switch (d.button) {
    case 'update':
      return { label: 'Update now', run: () => tell(api.secondUpdate()) };
    case 'repair':
      return { label: 'Repair them', run: () => tell(api.secondRepair(null)) };
    case 'open':
      return { label: 'Show', run: () => openSettings('second') };
    default:
      return undefined;
  }
}

let listening = false;
/** Once: says how its jobs ended, and the odd reminder, wherever you are. */
export function listenForSecondCopy() {
  if (listening) return;
  listening = true;
  onEvent<SecondDone>('second-done', (d) => {
    if (d.text) say(d.text, d.error ? 'problem' : d.button ? 'note' : 'done', buttonFor(d));
  });
}

const DAY = 86_400_000;

/** "12 days ago". */
export function ago(at: number, now = Date.now()): string {
  const min = Math.max(0, Math.round((now - at) / 60_000));
  if (min < 1) return 'just now';
  if (min < 60) return `${min} ${min === 1 ? 'minute' : 'minutes'} ago`;
  const h = Math.round(min / 60);
  if (h < 24) return `${h} ${h === 1 ? 'hour' : 'hours'} ago`;
  const d = Math.floor((now - at) / DAY);
  return d <= 1 ? 'yesterday' : `${d} days ago`;
}

/** It is time for an update (the same days as the reminder). */
export const isLate = (c: SecondCopy, now = Date.now()) => c.updatedAt != null && c.remindDays > 0 && now - c.updatedAt >= c.remindDays * DAY;

/** How long the first copy takes, roughly: "about 25 minutes". */
export function roughTime(seconds: number): string {
  if (seconds < 90) return 'about a minute';
  const min = seconds / 60;
  if (min < 55) return `about ${min < 10 ? Math.round(min) : Math.round(min / 5) * 5} minutes`;
  const h = min / 60;
  return h < 1.25 ? 'about an hour' : `about ${h < 10 ? Math.round(h * 2) / 2 : Math.round(h)} hours`;
}

/** "Copying… 1.2 GB of 8 GB" for the page while a job runs. */
export function runningText(r: SecondRunning): string {
  const what = r.what === 'update' ? 'Updating' : r.what === 'check' ? 'Checking' : 'Repairing';
  if (!r.total) return `${what}…`;
  return r.what === 'repair' ? `${what}… ${r.done} of ${r.total}` : `${what}… ${formatBytes(r.done)} of ${formatBytes(r.total)}`;
}

/** One line on how things are, with what matters most. */
export function headline(s: SecondStatus, now = Date.now()): { text: string; tone: 'good' | 'info' | 'bad' } {
  const c = s.copy!;
  if (c.ask?.left) return { text: 'It is left as it is, and not updated.', tone: 'info' };
  if (c.ask) return { text: 'It wasn’t updated: there is a question first.', tone: 'bad' };
  if (c.updatedAt == null) return { text: s.running ? 'The first copy is being made.' : 'The first copy isn’t finished. The next update goes on where it stopped.', tone: s.running ? 'info' : 'bad' };
  if (!c.checkOk) return { text: 'The last check found damage.', tone: 'bad' };
  if (c.lost) return { text: `${c.lost === 1 ? '1 file is' : `${c.lost} files are`} damaged in the vault and couldn’t be copied. “Check for damage” in Storage shows which.`, tone: 'bad' };
  if (isLate(c, now)) return { text: `The last update was ${ago(c.updatedAt, now)}. ${c.here ? 'Time for a new one.' : 'Connect its drive for a new one.'}`, tone: 'info' };
  return { text: c.here ? 'All is well.' : 'All is well. Its drive isn’t connected now.', tone: 'good' };
}
