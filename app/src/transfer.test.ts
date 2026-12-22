import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { TransferDone, TransferStatus } from './apitypes';
import { setFolderOpener } from './folderlink';
import { jobList } from './jobs';
import { act, dismiss, messagesNow } from './messages';
import { mockListeners } from './mockbus';
import { listenForTransfer, onTransferArrived, phoneLink } from './transfer';

vi.mock('./api', async (load) => {
  const real = await load<typeof import('./api')>();
  return { ...real, api: { ...real.api, transferStatus: () => new Promise(() => {}) } };
});

const emit = (name: string, p: unknown) => mockListeners.get(name)?.forEach((f) => f(p));
const status = (p: Partial<TransferStatus> = {}): TransferStatus => ({
  listening: true, port: 1, peers: [{ id: 'p', name: 'Telefon', pairedAt: 0, connected: true }], connected: 'Telefon', pairing: null, busy: false, waiting: 0, ...p,
});
const done = (p: Partial<TransferDone>): TransferDone => ({ dir: 'receive', done: 0, have: 0, cant: 0, failed: [], stopped: null, folder: null, ...p });

beforeEach(() => {
  listenForTransfer();
  messagesNow().slice().forEach((m) => dismiss(m.id));
  emit('transfer-status', status());
});

describe('what the window makes of the transfer events', () => {
  it('the menus only hear about the phone coming and going, not about every step', () => {
    const before = phoneLink();
    expect(before).toEqual({ paired: true, connected: 'Telefon' });
    emit('transfer-status', status({ busy: true }));
    emit('transfer-progress', { dir: 'send', done: 1, total: 5, bytes: 1, totalBytes: 5, current: 'a.jpg' });
    expect(phoneLink()).toBe(before);
    emit('transfer-status', status({ connected: null, waiting: 4 }));
    expect(phoneLink()).toEqual({ paired: true, connected: null });
  });

  it('what arrived can be opened, and files that failed are told apart from it', () => {
    const opened = vi.fn();
    setFolderOpener(opened);
    emit('transfer-done', done({ done: 3, folder: 77, failed: [['a', 'x'], ['b', 'y']] }));
    const [bad, ok] = messagesNow(); // problems on top
    expect([ok.kind, ok.actions?.[0].label, bad.kind, bad.actions?.[0].label]).toEqual(['done', 'Open folder', 'problem', 'Show which']);
    act(ok);
    expect(opened.mock.calls.map((c) => c[0])).toEqual([77]);
    // Nothing arrived: nothing to open.
    dismiss(bad.id);
    emit('transfer-done', done({ have: 2, folder: 77 }));
    expect(messagesNow().map((m) => m.actions)).toEqual([undefined]);
  });

  it('a big send from the phone, a thousand files at a time, is one message and one list', () => {
    vi.useFakeTimers();
    try {
      const ids = (from: number, n: number) => Array.from({ length: n }, (_, i) => from + i);
      emit('transfer-done', done({ done: 998, have: 1, failed: [['a', 'x']], folder: 5, landing: 1, ids: ids(0, 998) }));
      expect(messagesNow()).toEqual([]);
      emit('transfer-progress', { dir: 'receive', done: 40, total: 1000, bytes: 4, totalBytes: 100, current: 'b.jpg' });
      const job = jobList().find((j) => j.id === 'transfer-receive')!;
      expect([job.done, job.total, job.endedAt]).toEqual([1040, 2000, undefined]);
      vi.advanceTimersByTime(60_000); // it takes its time: still nothing said
      emit('transfer-done', done({ done: 1000, folder: 6, landing: 1, ids: ids(1000, 1000) }));
      expect(messagesNow()).toEqual([]);
      emit('transfer-done', done({ done: 3, folder: 6, landing: 1, ids: ids(2000, 3) }));
      const [m] = messagesNow();
      expect(messagesNow().length).toBe(1);
      expect(m.text).toMatch(/^2,001 items arrived .*1 you already had, 1 failed/);
      const opened = vi.fn();
      setFolderOpener(opened);
      act(m);
      expect(opened.mock.calls[0][0]).toBe(1); // they are in different folders: the one above them
      // Exactly a thousand and nothing more: said after a while. A small batch: at once.
      messagesNow().slice().forEach((x) => dismiss(x.id));
      emit('transfer-done', done({ done: 1000, folder: 5 }));
      vi.advanceTimersByTime(9000);
      expect(messagesNow().map((x) => x.text)).toEqual([expect.stringMatching(/^1,000 items/)]);
      emit('transfer-done', done({ done: 2, folder: 5 }));
      expect(messagesNow().length).toBe(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it('after locking nothing about the vault is shown', () => {
    emit('transfer-done', done({ done: 3, folder: 77, stopped: 'This vault locked.', locked: true }));
    expect(messagesNow()).toEqual([]);
  });

  it('the library reloads while files still arrive, and after viewable copies', () => {
    const reload = vi.fn();
    const off = onTransferArrived(reload);
    emit('transfer-arrived', { items: 3 });
    expect(reload).toHaveBeenCalledTimes(1);
    emit('transfer-copies-done', { made: 2, failed: [], stopped: false });
    expect(reload).toHaveBeenCalledTimes(2);
    emit('transfer-copies-done', { made: 0, failed: [['Playable copies', 'No tool.']], stopped: false });
    expect(reload).toHaveBeenCalledTimes(2);
    expect(messagesNow().map((m) => m.kind)).toEqual(['problem']);
    off();
  });
});
