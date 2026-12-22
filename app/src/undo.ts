// Undo for library edits (Ctrl+Z): each action records how to reverse
// itself. Deleting only moves things to the trash, so it can be undone too.
//
// Redo (Ctrl+Y, Ctrl+Shift+Z) does what was undone again. An action says how itself; one that
// can't be done again honestly (its undo removed something for good, or a saved file would have
// to be made anew) leaves that out: Ctrl+Y then says so and stops there, and what came after it
// is forgotten (it may have been done to things that aren't there any more). A new action clears
// the redo list. A redo never deletes anything for good.

import { useSyncExternalStore } from 'react';
import { count, errText } from './text';

export interface UndoEntry {
  /** What was done, e.g. "Moved 3 items". */
  label: string;
  undo: () => Promise<unknown>;
  /** Do it again after an undo; left out: it can't be done again. Things made new must come back with the same number (restored from the trash). */
  redo?: () => Promise<unknown>;
  at: number;
}

/** An undo that can never work, because what it is about is gone: said once, and Ctrl+Z goes on with the step before it. */
export class CantUndo extends Error {}
/** What an undo can answer: what did not go back ("2 items stay where they are…"), said after what was undone. */
export class UndoNote {
  constructor(readonly text: string) {}
}

const MAX = 50;
/** An undo that keeps failing is dropped after this many tries, so it doesn't stand in the way of the ones before it. */
const TRIES = 3;
const failed = new WeakMap<UndoEntry, number>();
let stack: UndoEntry[] = [];
/** What was undone, the last one at the end. One without a `redo` is only ever first. */
let undone: UndoEntry[] = [];
/** Counts new actions; and how often everything was forgotten. */
let pushed = 0;
let cleared = 0;
let clearedAt = 0;
const subs = new Set<() => void>();
const notify = () => subs.forEach((f) => f());

/** Record an undoable action (the library also says it): see `pushUndo`. */
export type Did = (label: string, undo: () => Promise<unknown>, redo?: () => Promise<unknown>, began?: number) => void;

/**
 * `began` (ms): it went on by itself in the background since then (an import, a big copy). It goes below what you did
 * meanwhile, so Ctrl+Z is about your own last action, and Ctrl+Y keeps what it has. One from before the vault was
 * closed isn't taken: its item numbers would mean other things now.
 */
export function pushUndo(label: string, undo: () => Promise<unknown>, redo?: () => Promise<unknown>, began?: number) {
  if (began != null) {
    // (An undo at work may still put its step back: after that.)
    void inTurn(async () => {
      if (began < clearedAt) return;
      let i = stack.length;
      while (i > 0 && stack[i - 1].at > began) i -= 1;
      stack = [...stack.slice(0, i), { label, undo, redo, at: began }, ...stack.slice(i)].slice(-MAX);
      notify();
    });
    return;
  }
  pushed += 1;
  stack = [...stack.slice(-(MAX - 1)), { label, undo, redo, at: Date.now() }];
  undone = [];
  notify();
}

/** When something that ends in the background was asked for ("import-7", "convert"): for `pushUndo`. */
const asked = new Map<string, number>();
export const noteBegan = (what: string) => void asked.set(what, Date.now());
export const beganAt = (what: string): number | undefined => asked.get(what);

// One step at a time: Ctrl+Z pressed twice quickly, or Ctrl+Y while an undo is still at work,
// waits for the one before it.
let queue: Promise<unknown> = Promise.resolve();
function inTurn<T>(fn: () => Promise<T>): Promise<T> {
  const p = queue.then(fn);
  queue = p.catch(() => {});
  return p;
}

/** Undo the most recent action; returns its label (and what did not go back), or null if there was none. One that fails stays, to be tried again. */
export function undoLast(): Promise<string | null> {
  return inTurn(async () => {
    const e = stack[stack.length - 1];
    if (!e) return null;
    stack = stack.slice(0, -1);
    notify();
    const at = [pushed, cleared];
    let said: unknown;
    try {
      said = await e.undo();
    } catch (x) {
      // (Perhaps half undone: what came after it isn't done again on top of that.)
      undone = [];
      const tries = (failed.get(e) ?? 0) + 1;
      failed.set(e, tries);
      const locked = at[1] !== cleared;
      const over = x instanceof CantUndo || locked;
      if (!over && tries < TRIES) {
        // Back to its place, below anything new done meanwhile.
        const i = Math.max(0, stack.length - (pushed - at[0]));
        stack = [...stack.slice(0, i), e, ...stack.slice(i)];
      }
      notify();
      if (!over && tries >= TRIES) throw new Error(`${errText(x)} (Tried ${TRIES} times: Ctrl+Z goes on with the step before it.)`);
      throw x;
    }
    // (Something new was done meanwhile: nothing to do again.)
    if (at[0] === pushed && at[1] === cleared) {
      undone = e.redo ? [...undone, e] : [e];
      notify();
    }
    return said instanceof UndoNote ? `${e.label} · ${said.text}` : e.label;
  });
}

/** Do the last undone action again: its label, and `done: false` when that can't be done again. Null: nothing was undone. */
export function redoLast(): Promise<{ label: string; done: boolean } | null> {
  return inTurn(async () => {
    const e = undone[undone.length - 1];
    if (!e) return null;
    if (!e.redo) return { label: e.label, done: false };
    undone = undone.slice(0, -1);
    notify();
    const was = cleared;
    const back = () => {
      if (was === cleared) stack = [...stack.slice(-(MAX - 1)), { ...e, at: Date.now() }];
      notify();
    };
    try {
      await e.redo();
    } catch (x) {
      // (Perhaps half done: Ctrl+Z puts that back, not what was done before it.)
      undone = [];
      back();
      throw x;
    }
    back();
    return { label: e.label, done: true };
  });
}

/** What Ctrl+Y says when it is done (or why it isn't). */
export const redoText = (r: { label: string; done: boolean } | null) =>
  !r ? 'Nothing to do again' : r.done ? `Done again: ${r.label}` : `This can’t be done again: ${r.label}`;

/** Ctrl+Y or Ctrl+Shift+Z. */
export const isRedoKey = (e: { key: string; ctrlKey: boolean; metaKey: boolean; shiftKey: boolean; altKey: boolean }) => {
  const k = e.key.toLowerCase();
  return (e.ctrlKey || e.metaKey) && !e.altKey && ((k === 'y' && !e.shiftKey) || (k === 'z' && e.shiftKey));
};

/** The most recent action (what Ctrl+Z would undo), or null. */
export function peekUndo(): UndoEntry | null {
  return stack[stack.length - 1] ?? null;
}

/** What Ctrl+Y would do again, or null (also when it can't be done again). */
export function peekRedo(): UndoEntry | null {
  const e = undone[undone.length - 1];
  return e?.redo ? e : null;
}

/** Something was deleted for good: what was undone before that isn't done again (it may be about those things). */
export function clearRedo() {
  if (!undone.length) return;
  undone = [];
  notify();
}

export function clearUndo() {
  cleared += 1;
  clearedAt = Date.now();
  stack = [];
  undone = [];
  notify();
}

const subscribe = (f: () => void) => {
  subs.add(f);
  return () => subs.delete(f);
};

export const useUndoTop = (): UndoEntry | null => useSyncExternalStore(subscribe, peekUndo);
export const useRedoTop = (): UndoEntry | null => useSyncExternalStore(subscribe, peekRedo);

export const plural = (n: number, one: string, many = `${one}s`) => `${count(n)} ${n === 1 ? one : many}`;
