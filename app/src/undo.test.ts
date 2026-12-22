// Undo and redo (Ctrl+Z, Ctrl+Y): what can be done again, in which order, and when that is forgotten.

import { beforeEach, describe, expect, it } from 'vitest';
import { CantUndo, clearRedo, clearUndo, isRedoKey, peekRedo, peekUndo, pushUndo, redoLast, redoText, undoLast, UndoNote } from './undo';

/** What was done and undone, in order. */
let log: string[] = [];
const step = (name: string, redo = true) =>
  pushUndo(name, async () => log.push(`-${name}`), redo ? async () => log.push(`+${name}`) : undefined);

beforeEach(() => {
  clearUndo();
  log = [];
});

it('does what was undone again, the last undone one first, and that can be undone once more', async () => {
  for (const n of ['a', 'b', 'c']) step(n);
  await undoLast();
  await undoLast();
  expect(await redoLast()).toEqual({ label: 'b', done: true });
  expect(await redoLast()).toEqual({ label: 'c', done: true });
  expect(await redoLast()).toBeNull();
  expect(await undoLast()).toBe('c');
  expect(log).toEqual(['-c', '-b', '+b', '+c', '-c']);
});

it('a new action clears the redo list', async () => {
  step('a');
  await undoLast();
  expect(peekRedo()?.label).toBe('a');
  step('b');
  expect(peekRedo()).toBeNull();
  expect(await redoLast()).toBeNull();
  expect(log).toEqual(['-a']);
});

it('one that can’t be done again says so, stays there, and what came after it is never done without it', async () => {
  step('earlier');
  step('copies', false); // its undo removes the copies for good
  step('favourite the copies');
  await undoLast();
  expect(peekRedo()?.label).toBe('favourite the copies');
  await undoLast();
  expect(peekRedo()).toBeNull();
  await undoLast();
  expect((await redoLast())?.done).toBe(true); // "earlier"
  for (let k = 0; k < 3; k++) expect(await redoLast()).toEqual({ label: 'copies', done: false });
  expect(log.filter((x) => x.startsWith('+'))).toEqual(['+earlier']);
  expect(peekUndo()?.label).toBe('earlier');
  expect(redoText({ label: 'copies', done: false })).toContain('can’t be done again');
});

it('keys pressed quickly wait for each other', async () => {
  let free = () => {};
  pushUndo('a', () => Promise.resolve(log.push('-a')), async () => log.push('+a'));
  pushUndo('slow', () => new Promise<void>((r) => { free = () => { log.push('-slow'); r(); }; }), async () => log.push('+slow'));
  const all = [undoLast(), redoLast(), undoLast(), undoLast()];
  await Promise.resolve();
  await Promise.resolve();
  free();
  await all[0];
  await all[1];
  await new Promise((r) => setTimeout(r, 0));
  free();
  await Promise.all(all);
  expect(log).toEqual(['-slow', '+slow', '-slow', '-a']);
});

it('something new done while an undo is still at work: the undone one isn’t done again on top of it', async () => {
  let free = () => {};
  pushUndo('slow', () => new Promise<void>((r) => { free = r; }), async () => log.push('+slow'));
  const p = undoLast();
  await new Promise((r) => setTimeout(r, 0));
  step('new');
  free();
  await p;
  expect(await redoLast()).toBeNull();
  expect(peekUndo()?.label).toBe('new');
});

it('a step that fails is said, and nothing after it is done again', async () => {
  pushUndo('bad undo', () => Promise.reject(new Error('no')), async () => log.push('+bad undo'));
  step('b');
  await undoLast();
  await expect(undoLast()).rejects.toThrow('no');
  expect(await redoLast()).toBeNull();
  clearUndo();
  pushUndo('bad redo', async () => log.push('-bad redo'), () => Promise.reject(new Error('full')));
  step('after');
  await undoLast();
  await undoLast();
  await expect(redoLast()).rejects.toThrow('full');
  expect(await redoLast()).toBeNull();
  // Perhaps it was half done: Ctrl+Z puts that back first.
  log = [];
  expect(await undoLast()).toBe('bad redo');
  expect(log).toEqual(['-bad redo']);
  expect(peekUndo()).toBeNull();
});

it('an undo that failed is still there, in its place, and works the next time', async () => {
  let busy = true;
  let free = () => {};
  step('before');
  pushUndo('moved', async () => {
    if (!busy) return log.push('-moved');
    await new Promise<void>((r) => { free = r; });
    throw new Error('The library is busy');
  }, async () => log.push('+moved'));
  const p = undoLast();
  await new Promise((r) => setTimeout(r, 0));
  step('done meanwhile');
  free();
  await expect(p).rejects.toThrow('busy');
  busy = false;
  expect([await undoLast(), await undoLast(), await undoLast()]).toEqual(['done meanwhile', 'moved', 'before']);
  await redoLast();
  expect(await redoLast()).toEqual({ label: 'moved', done: true });
});

it('one that keeps failing doesn’t stand in the way for ever; one that can’t work at all goes at once', async () => {
  step('before');
  pushUndo('bad', () => Promise.reject(new Error('no')));
  await expect(undoLast()).rejects.toThrow(/^no$/);
  await expect(undoLast()).rejects.toThrow(/^no$/);
  await expect(undoLast()).rejects.toThrow('the step before it');
  expect(peekUndo()?.label).toBe('before');
  pushUndo('gone', () => Promise.reject(new CantUndo('deleted for good')));
  await expect(undoLast()).rejects.toThrow('deleted for good');
  expect(peekUndo()?.label).toBe('before');
});

it('locked while an undo was at work: it doesn’t come back into the next vault', async () => {
  pushUndo('a', async () => {
    clearUndo();
    throw new Error('locked');
  });
  await expect(undoLast()).rejects.toThrow('locked');
  expect(peekUndo()).toBeNull();
});

it('says what did not go back', async () => {
  pushUndo('Moved 3 items', async () => new UndoNote('1 item stays'));
  expect(await undoLast()).toBe('Moved 3 items · 1 item stays');
});

it('locking forgets both, deleting for good forgets what could be done again', async () => {
  step('a');
  step('b');
  await undoLast();
  clearRedo();
  expect(await redoLast()).toBeNull();
  expect(peekUndo()?.label).toBe('a');
  await undoLast();
  clearUndo();
  expect(await redoLast()).toBeNull();
});

it('the keys', () => {
  const k = (key: string, o = {}) => isRedoKey({ key, ctrlKey: true, metaKey: false, shiftKey: false, altKey: false, ...o });
  expect([k('y'), k('Z', { shiftKey: true }), k('z'), k('Y', { shiftKey: true }), k('y', { ctrlKey: false }), k('y', { altKey: true })])
    .toEqual([true, true, false, false, false, false]);
});

describe('something that went on in the background', () => {
  const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
  const ended = async (name: string, began: number) => {
    pushUndo(name, async () => log.push(`-${name}`), async () => log.push(`+${name}`), began);
    await sleep(1);
  };

  it('goes below what you did since it began, above what came before', async () => {
    step('before');
    await sleep(5);
    const began = Date.now();
    await sleep(5);
    step('mine');
    await ended('import', began);
    for (const n of ['mine', 'import', 'before']) expect(await undoLast()).toBe(n);
  });

  it('does not clear what can be done again', async () => {
    const began = Date.now();
    step('mine');
    await undoLast();
    await ended('import', began);
    expect(await redoLast()).toEqual({ label: 'mine', done: true });
    expect(log).toEqual(['-mine', '+mine']);
  });

  it('keeps its place when an undo that is at work fails meanwhile', async () => {
    const began = Date.now();
    await sleep(5);
    let fail = (_: Error) => {};
    pushUndo('mine', () => new Promise((_, no) => { fail = no; }));
    const u = undoLast();
    await sleep(1);
    pushUndo('import', async () => {}, undefined, began);
    fail(new Error('busy'));
    await expect(u).rejects.toThrow('busy');
    await sleep(1);
    expect(peekUndo()?.label).toBe('mine');
  });

  it('is not taken over into the next vault', async () => {
    const began = Date.now();
    await sleep(5);
    clearUndo();
    await ended('import', began);
    expect(peekUndo()).toBeNull();
  });
});
