// The People page (components/People.tsx) and "Who is this?" (FaceBoxes.tsx): the order, naming with the keyboard, "See all", confirming for everybody.
/* eslint-disable @typescript-eslint/no-explicit-any */

import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { $, $$, button, calls, click, closeLibrary, folder, item, openLibrary, undo, until, world } from '../testing/libraryworld';
import { event } from '../testing/fakepage';
import { mock } from '../apimock';

vi.setConfig({ testTimeout: 40_000 });

const face = (id: number, sure = true) => ({ faceId: id, item: item(id, null), frameMs: 0, x: 0.1, y: 0.1, w: 0.2, h: 0.2, confidence: 50, sure });
let groups: any[] = [];
let known: any[] = [];
let guesses: [number, number][] = [];
const group = (key: number, faceIds: number[]) => ({ key, faceIds, samples: [face(faceIds[0])], photos: faceIds.length });
const person = (id: number, name: string, suggestions: any[] = []) => ({
  person: { folder: id, name, known: 5, recognised: 0, unsure: 0, photos: 9 }, suggestions, suggestionsTotal: suggestions.length, recent: [], recentTotal: 0, owner: null,
});
const base = mock.call;
mock.call = async (cmd: string, a: any) => {
  const r = await base.call(mock, cmd, a);
  const status = { queued: 0, scanned: 4, faces: 4, failed: 0 };
  switch (cmd) {
    case 'library_folders': return (r as any[]).map((f) => ({ ...f, person: f.name !== 'Family' }));
    case 'faces_review': return { people: known, unknown: groups, unknownTotal: groups.length, hidden: [], merges: [], status };
    case 'faces_group': return [4, 3, 2, 1].map((id) => face(id, id < 4)).slice(a.skip, a.skip + a.take);
    case 'faces_said': return a.faceIds.map((id: number) => ({ id }));
    case 'faces_matches': return guesses;
    case 'faces_accept': case 'faces_new_person': {
      groups = groups.filter((g) => !g.faceIds.includes(a.faceIds[0]));
      const accepted = { named: 3, unsure: 1, moved: 0, tagged: 0 };
      return cmd === 'faces_accept' ? accepted : { folder: 50, accepted };
    }
    case 'faces_accept_all': return a.answers.flatMap((x: any) => x[1]).length;
    default: return r;
  }
};

beforeEach(() => {
  world.folders = [folder(1, 'Anna')];
  world.items = [1, 2, 3, 4, 5, 6, 7, 8].map((id) => item(id, null));
  groups = [group(1, [1, 2, 3, 4])];
  known = [];
  guesses = [];
});
afterEach(closeLibrary);

it('the least typical face comes first; what is unticked there isn’t named, and is said not to be them', async () => {
  await openLibrary({ kind: 'people' } as any);
  await until(() => button('See all'), 'the found group');
  await click(button('See all'));
  await until(() => $$('.face-pick').length === 4, 'its faces');
  await click($$('.face-pick')[0]);
  expect($('[role="dialog"]').textContent).toContain('3 of 4 faces ticked');
  await click($$('[role="dialog"] button').find((b) => b.textContent.startsWith('Who is this')));
  await until(() => $$('.who-row').length, 'the people');
  await click($$('.who-row')[0]);
  await until(() => calls('faces_reject').length, 'it is said');
  expect(calls('faces_accept')[0][1]).toEqual({ faceIds: [1, 2, 3], person: 1, seen: [3, 2, 1] });
  expect(calls('faces_reject')[0][1]).toEqual({ faceIds: [4], person: 1 });
  await until(() => /1 face looks less like the others/.test($$('.msg-text').map((e) => e.textContent).join()), 'what was done');
  await undo.undoLast();
  expect(calls('faces_put_back')[0][1].was.map((w: any) => w.id)).toEqual([1, 2, 3, 4]);
});

const press = async (key: string, more: Record<string, unknown> = {}) => {
  $('.who-pop input').dispatchEvent(event('keydown', { key, ...more }));
  await new Promise((r) => setTimeout(r, 30));
};
const type = async (text: string) => {
  const box = $('.who-pop input');
  // (As React hears it: the value set past its own setter.)
  Object.getOwnPropertyDescriptor(Object.getPrototypeOf(box), 'value')?.set?.call(box, text);
  if (box.value !== text) box.value = text;
  box.dispatchEvent(event('input', {}));
  await until(() => $('.who-pop input')?.value === text, 'it is typed');
};

it('Enter takes the best guess, and the next group opens by itself', async () => {
  world.folders = [folder(1, 'Anna'), folder(2, 'Bea')];
  groups = [group(1, [1, 2]), group(3, [3, 4]), group(5, [5, 6])];
  guesses = [[2, 90]];
  await openLibrary({ kind: 'people' } as any);
  await until(() => $$('.found').length === 3, 'the groups');
  await click($$('.found button').filter((b) => b.textContent.startsWith('Who is this'))[1]);
  await until(() => $('.who-row.at'), 'the best guess is highlighted');
  expect($('.who-row.at').textContent).toContain('Bea');
  await press('Enter', { repeat: true });
  expect(calls('faces_accept')).toHaveLength(0); // (a key held down names nobody)
  await press('Enter');
  await until(() => calls('faces_accept').length, 'it is said');
  expect(calls('faces_accept')[0][1]).toEqual({ faceIds: [3, 4], person: 2, seen: [] });
  // The one after it, not the first of the page.
  await until(() => calls('faces_matches').length === 2 && $('.who-pop'), 'the next one opens');
  expect(calls('faces_matches')[1][1].face).toBe(5);
});

it('with nobody it looks like Enter names nobody until a row is chosen with the arrows', async () => {
  world.folders = [folder(1, 'Anna'), folder(2, 'Bea')];
  await openLibrary({ kind: 'people' } as any);
  await until(() => $$('.found').length === 1, 'the group');
  await click(button('Who is this'));
  await until(() => $$('.who-row').length === 2, 'the people');
  await press('Enter');
  expect([$$('.who-row.at').length, calls('faces_accept').length]).toEqual([0, 0]);
  await press('ArrowDown');
  await press('ArrowDown');
  await press('ArrowDown');
  await press('ArrowUp');
  expect($('.who-row.at').textContent).toContain('Anna');
  await press('Enter');
  await until(() => calls('faces_accept').length, 'it is said');
  expect(calls('faces_accept')[0][1].person).toBe(1);
});

it('a weak guess is shown first, but Enter does not take it by itself', async () => {
  world.folders = [folder(1, 'Anna'), folder(2, 'Bea')];
  guesses = [[2, 45]];
  await openLibrary({ kind: 'people' } as any);
  await until(() => $$('.found').length === 1, 'the group');
  await click(button('Who is this'));
  await until(() => $('.who-row.likely'), 'the guess');
  expect($$('.who-row')[0].textContent).toContain('Bea');
  await press('Enter');
  expect([$$('.who-row.at').length, calls('faces_accept').length]).toEqual([0, 0]);
});

it('a name nobody has: Enter makes the person where most people’s folders are', async () => {
  world.folders = [folder(9, 'Family'), folder(1, 'Anna', 9), folder(2, 'Bea', 9), folder(3, 'Carl')];
  await openLibrary({ kind: 'people' } as any);
  await until(() => $$('.found').length === 1, 'the group');
  await click(button('Who is this'));
  await until(() => $$('.who-row').length >= 3, 'the people');
  await type('Dora');
  await until(() => $$('.who-row').length === 1, 'only the new one');
  expect($('.who-row.at').textContent).toContain('New person “Dora”');
  await press('Enter');
  await until(() => calls('faces_new_person').length, 'she is made');
  expect(calls('faces_new_person')[0][1]).toEqual({ name: 'Dora', parent: 9, faceIds: [1, 2, 3, 4], group: true });
});

it('what needs an answer is on top; everyone else is a tile that opens; all ticked ones are confirmed in one undoable go', async () => {
  world.folders = [folder(1, 'Anna'), folder(2, 'Bea'), folder(3, 'Carl')];
  known = [person(1, 'Anna'), person(2, 'Bea', [face(5), face(6, false)]), person(3, 'Carl', [face(7)])];
  await openLibrary({ kind: 'people' } as any);
  await until(() => $$('.people-tile').length === 1, 'the page');
  const text: string = $('.people').textContent;
  const order = ['Found people', 'Is this Bea?', 'Is this Carl?', 'Everyone else'].map((x) => text.indexOf(x));
  expect(order.every((x, i) => x >= 0 && (i === 0 || x > order[i - 1]))).toBe(true);
  expect(text).not.toContain('Nothing to check.Anna');
  await click($('.people-tile'));
  expect($('.people').textContent).toContain('learned from 5 faces');
  // Bea's unsure one is ticked by hand first.
  await click($$('.face-pick')[1]);
  await click(button('Confirm the ticked ones of everybody (3)'));
  await until(() => calls('faces_accept_all').length, 'it is said');
  expect(calls('faces_accept_all')[0][1].answers).toEqual([[2, [5, 6]], [3, [7]]]);
  await until(() => undo.peekUndo(), 'it can be undone');
  await undo.undoLast();
  expect(calls('faces_put_back')[0][1].was.map((w: any) => w.id)).toEqual([5, 6, 7]);
});
