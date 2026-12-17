// What you say about faces (who it is, not them, not important), with a way
// back: what was said about those faces before is asked for first and put back
// by Ctrl+Z or the message's Undo, exactly (faces.rs `said_about`, `put_back`).

import { api, type FaceWas } from './api';
import { say } from './messages';
import { peekUndo, pushUndo, undoLast } from './undo';
import { errText } from './text';

const subs = new Set<() => void>();
/** Faces were put back by an undo: pages and pictures showing them load them again. */
export function onFacesPutBack(cb: () => void): () => void {
  subs.add(cb);
  return () => void subs.delete(cb);
}
const putBack = () => subs.forEach((f) => f());

/** An undoable change of faces: `run` does it, `undo` takes it back, `redo` does it again after that (left out: that can't be done). */
export async function undoable<T>(label: string, run: () => Promise<T>, undo: (done: T) => Promise<unknown>, redo?: () => Promise<unknown>): Promise<T> {
  const done = await run();
  pushUndo(label, async () => {
    await undo(done);
    putBack();
  }, redo && (async () => {
    await redo();
    putBack();
  }));
  return done;
}

/** Say something about these faces; Ctrl+Z puts back what was said before, Ctrl+Y what was said then. */
export async function sayAboutFaces<T>(ids: number[], label: string, run: () => Promise<T>): Promise<T> {
  const was = await api.facesSaid(ids);
  let then: FaceWas[] = [];
  return undoable(label, run, async () => {
    then = await api.facesSaid(ids);
    await api.facesPutBack(was);
  }, () => api.facesPutBack(then));
}

/** A result with an Undo button (for the change just made; after another one, Ctrl+Z goes back step by step). */
export function sayWithUndo(text: string) {
  const mine = peekUndo();
  say(text, 'done', mine ? [{
    label: 'Undo',
    run: () => {
      if (peekUndo() !== mine) return void say('Something else was done after that. Ctrl+Z undoes one step at a time.', 'note');
      undoLast().then((l) => say(`Undone: ${l}`, 'done')).catch((e) => say(`Couldn't undo: ${errText(e)}`, 'problem'));
    },
  }] : undefined);
}
