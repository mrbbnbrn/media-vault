// One place for the app's pop-up messages: short notes, results and problems
// all show in the same stack at the top right, above dialogs (they used to
// appear in four places, some hidden under an open dialog). Problems go on
// top. Each closes by itself after a while (autodismiss.ts); hovering keeps
// the stack open.
//
//   say('Copied 3 items')               a note
//   say('Everything is saved.', 'done') a result
//   say('The drive is full', 'problem') a problem (stays longer, red)
//   say('12 items arrived', 'done', { label: 'Open folder', run: () => … })
//                                       with a button (or a list of them); pressing it closes the message

import { useSyncExternalStore } from 'react';

export type MessageKind = 'note' | 'done' | 'problem';

/** A button on a message ("Open folder", "Show"). Pressing it closes the message. */
export interface MessageAction {
  label: string;
  run: () => void;
}

export interface Message {
  id: number;
  text: string;
  kind: MessageKind;
  actions?: MessageAction[];
  /** It was closed by hand (not by itself after a while). */
  closed?: () => void;
}

let list: Message[] = [];
let nextId = 1;
const subs = new Set<() => void>();
const changed = () => subs.forEach((f) => f());

/** Show a message; the same text again just moves it to the top instead of repeating it. Returns its id. */
export function say(text: string, kind: MessageKind = 'note', action?: MessageAction | MessageAction[], closed?: () => void): number {
  const id = nextId++;
  const actions = action ? [action].flat() : [];
  list = [{ id, text, kind, ...(actions.length ? { actions } : {}), ...(closed ? { closed } : {}) }, ...list.filter((m) => m.text !== text)].slice(0, 6);
  changed();
  return id;
}

export function dismiss(id: number) {
  const before = list.length;
  list = list.filter((m) => m.id !== id);
  if (list.length !== before) changed();
}

/** A button of a message was pressed: the message goes, then its action runs. */
export function act(m: Message, a: MessageAction | undefined = m.actions?.[0]) {
  dismiss(m.id);
  a?.run();
}

/**
 * The vault was locked: every message goes, problems too (they can name files and folders, and their buttons
 * lead into the vault). What couldn't be saved is told on its own (locking.ts, the start screen).
 */
export function dropVaultMessages() {
  if (!list.length) return;
  list = [];
  changed();
}

/** For code outside React (and the tests): what is shown now. */
export const messagesNow = (): readonly Message[] => list;

/** Problems first, then the newest. */
export function useMessages(): Message[] {
  return useSyncExternalStore(
    (f) => {
      subs.add(f);
      return () => subs.delete(f);
    },
    () => list,
  );
}

export const shownOrder = (ms: Message[]) => [...ms.filter((m) => m.kind === 'problem'), ...ms.filter((m) => m.kind !== 'problem')];
