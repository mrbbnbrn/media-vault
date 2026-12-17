// Browser preview only: the second copy of the vault on a pretend drive E:.
// Nothing is set up at first; add ?secondcopy to the address to start with
// one that was last updated 16 days ago. Jobs run through progress events.

import type { SecondCopy, SecondDone, SecondOffer, SecondRunning, SecondStatus, SecondWhen } from './apitypes';
import { mockListeners } from './mockbus';
import { noteEvent } from './perf';

const emit = (name: string, payload: unknown) => {
  noteEvent(name);
  mockListeners.get(name)?.forEach((f) => f(payload));
};

const DAY = 86_400_000;
const BYTES = 8.2e9;
const fresh = (path: string): SecondCopy => ({
  path, here: true, when: 'day', remindDays: 14, updatedAt: null, items: 0, bytes: 0, checkedAt: null, check: '', checkOk: true,
  oldPassword: false, repairable: 0, lost: 0, ask: null, full: false, trouble: null,
});

const st: SecondStatus = { notPossible: null, copy: null, running: null };
if (typeof location !== 'undefined' && /[?&]secondcopy\b/.test(location.search)) {
  st.copy = { ...fresh('E:\\Photos - second copy'), when: 'off', updatedAt: Date.now() - 16 * DAY, items: 1284, bytes: BYTES, repairable: 2 };
}

if (typeof location !== 'undefined' && /[?&]secondcopy=ask\b/.test(location.search)) {
  st.copy!.ask = {
    id: 'q1', yes: 'Make the copy like the vault', copyAt: Date.now() - 2 * DAY, vaultAt: Date.now() - 30 * DAY, copyItems: 1284, vaultItems: 1190, onlyCopy: 94, onlyVault: 0, left: false,
    text: 'This isn’t the vault the second copy was made from last: it was put back from an older folder, or another PC updated the copy. Making the copy like the vault deletes 94 files (1.1 GB) for good that only the copy has.',
  };
}

let timer: ReturnType<typeof setInterval> | null = null;
function end(d: Partial<SecondDone>) {
  if (timer) clearInterval(timer);
  timer = null;
  st.running = null;
  emit('second-done', { text: null, error: false, button: null, repaired: [], ...d });
}

function run(what: SecondRunning['what'], total: number, done: () => Partial<SecondDone>) {
  if (st.running) throw new Error('That is already running.');
  if (!st.copy) throw new Error('No second copy is set up.');
  st.running = { what, byHand: true, done: 0, total };
  emit('second-progress', { ...st.running });
  timer = setInterval(() => {
    const r = st.running!;
    r.done = Math.min(r.total, r.done + r.total / 12);
    if (r.done >= r.total) end(done());
    else emit('second-progress', { ...r });
  }, 250);
}

export function secondAnswer(cmd: string, a: Record<string, unknown>): unknown {
  switch (cmd) {
    case 'cancel_task':
      if (st.running) end({ text: 'Stopped. What was done so far is kept.' });
      return null;
    case 'second_status':
      return structuredClone(st);
    case 'second_look': {
      const folder = a.folder as string;
      const inside = folder.startsWith('D:\\Vaults\\Photos');
      return {
        path: inside ? folder : `${folder}\\Photos - second copy`, again: false, bytes: BYTES, free: 9.1e11, seconds: 95,
        refused: inside ? 'That folder is inside the vault. Choose one on another drive.'
          : folder.startsWith('D:') ? 'This is the drive the vault is on: if it fails, both are gone, and it would only fill up. Choose a folder on another drive.' : null,
      } satisfies SecondOffer;
    }
    case 'second_set':
      st.copy = fresh(`${a.folder as string}\\Photos - second copy`);
      return secondAnswer('second_update', {});
    case 'second_update':
      run('update', BYTES, () => {
        Object.assign(st.copy!, { updatedAt: Date.now(), items: 1284, bytes: BYTES, ask: null, trouble: null, oldPassword: false });
        return { text: 'The second copy is up to date: 1284 files, 8.2 GB.' };
      });
      return null;
    case 'second_leave':
      if (st.copy?.ask) st.copy.ask.left = true;
      return null;
    case 'second_bring': {
      const n = st.copy?.ask?.onlyCopy ?? 0;
      run('repair', Math.max(1, n), () => {
        if (st.copy?.ask) Object.assign(st.copy.ask, { onlyCopy: 0, text: 'This isn’t the vault the second copy was made from last. The copy has no file the vault lacks.' });
        return { text: `${n} files are back in the vault, in the folder “Recovered”.` };
      });
      return null;
    }
    case 'second_missing':
      return { set: !!st.copy?.updatedAt, here: true, items: [] };
    case 'second_check':
      run('check', BYTES, () => {
        const check = 'The second copy is good: 8.2 GB read back.';
        Object.assign(st.copy!, { checkedAt: Date.now(), check, checkOk: true });
        return { text: check };
      });
      return null;
    case 'second_repair': {
      const ids = (a.ids as number[] | null) ?? [];
      const n = ids.length || st.copy?.repairable || 0;
      run('repair', Math.max(1, n), () => {
        if (!ids.length) st.copy!.repairable = 0;
        return { text: `${n === 1 ? '1 file is' : `${n} files are`} good again, from the second copy.`, repaired: ids };
      });
      return null;
    }
    case 'second_settings':
      if (st.copy) Object.assign(st.copy, { when: a.when as SecondWhen, remindDays: a.remindDays as number });
      return null;
    case 'second_forget':
      st.copy = null;
      return null;
    default:
      return null;
  }
}
