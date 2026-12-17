import { beforeEach, describe, expect, it, vi } from 'vitest';

const said = vi.hoisted(() => ({ calls: [] as string[] }));
vi.mock('./api', async (real) => ({
  ...(await real<typeof import('./api')>()),
  api: {
    facesSaid: (ids: number[]) => (said.calls.push(`said ${ids}`), Promise.resolve(ids.map((id) => ({ id, person: 7, auto: true, namedAt: null, hidden: false, rejects: [] })))),
    facesPutBack: (was: { id: number; person: number }[]) => (said.calls.push(`back ${was.map((w) => `${w.id}:${w.person}`)}`), Promise.resolve(was.length)),
  },
}));

import { onFacesPutBack, sayAboutFaces, undoable } from './facesaid';
import { clearUndo, peekUndo, redoLast, undoLast } from './undo';

beforeEach(() => {
  said.calls = [];
  clearUndo();
});

describe('undo for what is said about faces', () => {
  it('remembers what was said before the change, and puts exactly that back', async () => {
    const told = vi.fn();
    const off = onFacesPutBack(told);
    await sayAboutFaces([4, 5], 'Not Anna', async () => said.calls.push('reject'));
    expect(said.calls).toEqual(['said 4,5', 'reject']);
    expect(await undoLast()).toBe('Not Anna');
    expect(said.calls.at(-1)).toBe('back 4:7,5:7');
    expect(told).toHaveBeenCalledTimes(1);
    off();
  });

  it('done again: what was said then is put back, without asking for it all once more', async () => {
    const told = vi.fn();
    const off = onFacesPutBack(told);
    const run = vi.fn(() => Promise.resolve());
    await sayAboutFaces([4], 'Not Anna', run);
    await undoLast();
    expect(await redoLast()).toEqual({ label: 'Not Anna', done: true });
    expect(said.calls).toEqual(['said 4', 'said 4', 'back 4:7', 'back 4:7']);
    expect([run.mock.calls.length, told.mock.calls.length]).toEqual([1, 2]);
    off();
  });

  it('a change that failed leaves nothing to undo', async () => {
    await expect(sayAboutFaces([4], 'x', () => Promise.reject(new Error('no')))).rejects.toThrow('no');
    expect(peekUndo()).toBeNull();
  });

  it('what the change answered goes to its undo (joining two people)', async () => {
    const part = vi.fn(() => Promise.resolve());
    await undoable('joined', () => Promise.resolve({ keep: 1, other: 2 }), part);
    await undoLast();
    expect(part).toHaveBeenCalledWith({ keep: 1, other: 2 });
  });
});
