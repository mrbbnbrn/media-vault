// Browser preview only: a pretend phone for the Wi-Fi transfer. "Pair a phone"
// shows a code after 2 s ("199 921", from "Telefon"); confirming pairs it and
// it connects a second later. Sending runs through progress events; in the
// console, window.__fakeReceive(n) pretends the phone sent n items (with
// `failed` of them failing) and window.__fakeDisconnect(true / false) takes it
// out of the Wi-Fi / brings it back: the rest of a send then goes on by itself.
// Add ?phone to the address to start with Telefon paired and connected.

import type { TransferDone, TransferPairing, TransferProgress, TransferQueued, TransferStatus } from './apitypes';
import { mockListeners } from './mockbus';
import { noteEvent } from './perf';

const emit = (name: string, payload: unknown) => {
  noteEvent(name);
  mockListeners.get(name)?.forEach((f) => f(payload));
};

const PHONE = 'Telefon';
const PORT = 47_610;

const startPaired = typeof location !== 'undefined' && /[?&]phone\b/.test(location.search);
const st: TransferStatus = {
  listening: startPaired,
  port: startPaired ? PORT : null,
  peers: startPaired ? [{ id: 'phone-1', name: PHONE, pairedAt: Math.floor(Date.now() / 1000) - 86_400 * 3, connected: true }] : [],
  connected: startPaired ? PHONE : null,
  pairing: null,
  busy: false,
  waiting: 0,
};

const timers = new Set<ReturnType<typeof setTimeout>>();
const later = (ms: number, f: () => void) => {
  const t = setTimeout(() => {
    timers.delete(t);
    f();
  }, ms);
  timers.add(t);
};
const stopPairingTimers = () => {
  timers.forEach(clearTimeout);
  timers.clear();
};

const changed = () => {
  st.listening = st.peers.length > 0 || st.pairing != null;
  st.port = st.listening ? PORT : null;
  emit('transfer-status', structuredClone(st));
};
const setPairing = (p: Partial<TransferPairing> | null) => {
  st.pairing = p == null ? null : { ...(st.pairing ?? { state: 'waiting', code: null, phoneName: null, expiresAt: 0, message: null }), ...p };
  changed();
};

/** A running batch (send or receive). */
let run: { stop: (why: 'you' | 'lost') => void } | null = null;

/** The phone is (back) here: what waited for it goes. */
function sendWaiting() {
  const n = st.waiting ?? 0;
  if (!n || !st.connected || run) return;
  st.waiting = 0;
  batch('send', n, NAMES);
}

/** Viewable copies of what arrived (HEIC, MOV…), one a second. */
let copies: ReturnType<typeof setInterval> | null = null;
function endCopies(made: number, stopped: boolean) {
  if (copies) clearInterval(copies);
  copies = null;
  emit('transfer-copies-done', { made, failed: [], stopped });
}
let copiesMade = 0;
function makeCopies(total: number) {
  if (!total || copies) return;
  copiesMade = 0;
  emit('transfer-copies', { done: 0, total });
  copies = setInterval(() => {
    copiesMade += 1;
    if (copiesMade >= total) endCopies(total, false);
    else emit('transfer-copies', { done: copiesMade, total });
  }, 1000);
}

function batch(dir: 'send' | 'receive', total: number, names: string[], failing = 0) {
  st.busy = true;
  changed();
  let done = 0;
  const per = 2_400_000;
  let stopped: string | null = null;
  let cancelled = false;
  let waiting = 0;
  const finish = () => {
    clearInterval(t);
    run = null;
    st.busy = false;
    changed();
    const failed: [string, string][] = Array.from({ length: Math.min(failing, done) }, (_, i) =>
      [names[i % names.length], i % 2 ? 'The phone couldn’t read it.' : 'The file arrived damaged.']);
    const rest = done - failed.length;
    const have = dir === 'send' ? Math.floor(rest / 4) : Math.min(1, rest);
    const d: TransferDone = {
      dir, done: rest - have, have, cant: dir === 'send' && done > 3 ? 1 : 0, failed, stopped, cancelled, waiting, locked: false,
      folder: dir === 'receive' ? 90_001 : null,
    };
    if (dir === 'receive' && d.done) emit('transfer-arrived', { items: d.done });
    emit('transfer-done', d);
    if (dir === 'receive') makeCopies(Math.min(2, d.done));
    sendWaiting();
  };
  const t = setInterval(() => {
    done += 1;
    const p: TransferProgress = { dir, done, total, bytes: done * per, totalBytes: total * per, current: names[(done - 1) % names.length] };
    emit('transfer-progress', p);
    if (dir === 'receive' && done % 10 === 0) emit('transfer-arrived', { items: done });
    if (done >= total) finish();
  }, 350);
  run = {
    stop: (why) => {
      cancelled = why === 'you';
      stopped = cancelled ? 'You stopped it.' : 'The connection to the phone was lost.';
      if (!cancelled && dir === 'send') {
        waiting = total - done;
        st.waiting = waiting;
      }
      finish();
    },
  };
}

const NAMES = ['IMG_20261102_181203.jpg', 'VID_20261101_094512.mp4', 'IMG_20261030_120044.heic', 'Screenshot_20261029.png', 'Party.gif'];

/** Answers the 8 transfer commands (transfer_*). */
export async function transferAnswer(cmd: string, a: Record<string, unknown>): Promise<unknown> {
  switch (cmd) {
    case 'transfer_status':
      return structuredClone(st);
    case 'transfer_pair_start':
      stopPairingTimers();
      setPairing({ state: 'waiting', code: null, phoneName: null, expiresAt: Date.now() + 120_000, message: null });
      later(2000, () => setPairing({ state: 'code', code: '199921', phoneName: PHONE }));
      later(120_000, () => setPairing({ state: 'failed', message: 'The two minutes ran out before the phone answered. Try again, with Aktarım open on the phone.' }));
      return;
    case 'transfer_pair_confirm':
      if (st.pairing?.state !== 'code') throw new Error('There is no code to confirm right now.');
      stopPairingTimers();
      if (!a.yes) {
        setPairing({ state: 'failed', message: 'You said the numbers don’t match, so nothing was paired. If you’re sure it’s your phone, try again.' });
        return;
      }
      setPairing({ state: 'confirmed' });
      later(1000, () => {
        st.peers = [...st.peers.filter((p) => p.name !== PHONE), { id: 'phone-1', name: PHONE, pairedAt: Math.floor(Date.now() / 1000), connected: false }];
        setPairing({ state: 'done', message: `Paired with ${PHONE}.` });
        later(1000, () => {
          st.peers = st.peers.map((p) => (p.id === 'phone-1' ? { ...p, connected: true } : p));
          st.connected = PHONE;
          changed();
          sendWaiting();
        });
      });
      return;
    case 'transfer_pair_cancel':
      stopPairingTimers();
      // A phone just paired still connects.
      if (st.pairing?.state === 'done' && !st.connected && st.peers.length) {
        st.peers = st.peers.map((p) => ({ ...p, connected: true }));
        st.connected = st.peers[0].name;
      }
      setPairing(null);
      return;
    case 'transfer_forget': {
      const gone = st.peers.find((p) => p.id === a.id);
      st.peers = st.peers.filter((p) => p.id !== a.id);
      if (gone && st.connected === gone.name) {
        run?.stop('lost');
        st.connected = null;
      }
      if (!st.peers.length) st.waiting = 0;
      changed();
      return;
    }
    case 'transfer_send': {
      if (!st.peers.length) throw new Error('No phone is paired with this vault yet. Pair it in Settings → Phone transfer.');
      const items = ((a.media as number[]) ?? []).length + ((a.folders as number[]) ?? []).length * 6;
      const waiting = !st.connected;
      if (items && (waiting || run)) {
        // Away: it waits for the phone. Busy: it goes after what is running.
        st.waiting = (st.waiting ?? 0) + items;
        changed();
      } else if (items) batch('send', items, NAMES);
      return { items, skipped: 0, waiting } satisfies TransferQueued;
    }
    case 'transfer_cancel':
      st.waiting = 0;
      changed();
      run?.stop('you');
      return;
    case 'transfer_copies_stop':
      if (copies) endCopies(copiesMade, true);
      return;
    default:
      return undefined;
  }
}

/** Console: pretend the phone sent `n` items, `failed` of which don't make it. */
function fakeReceive(n = 12, failed = 0) {
  if (!st.connected) {
    st.peers = st.peers.length ? st.peers.map((p) => ({ ...p, connected: true })) : [{ id: 'phone-1', name: PHONE, pairedAt: Math.floor(Date.now() / 1000), connected: true }];
    st.connected = st.peers[0].name;
  }
  if (!run) batch('receive', Math.max(1, n), NAMES, failed);
}
if (typeof window !== 'undefined') (window as unknown as { __fakeReceive: typeof fakeReceive }).__fakeReceive = fakeReceive;

/** Console: the phone drops off the Wi-Fi (or comes back). */
function fakeDisconnect(off = true) {
  if (off) st.connected = null;
  if (off) run?.stop('lost');
  st.peers = st.peers.map((p) => ({ ...p, connected: !off }));
  st.connected = off || !st.peers.length ? null : st.peers[0].name;
  changed();
  sendWaiting();
}
if (typeof window !== 'undefined') (window as unknown as { __fakeDisconnect: typeof fakeDisconnect }).__fakeDisconnect = fakeDisconnect;
