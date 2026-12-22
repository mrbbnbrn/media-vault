// "See all" of a found group on the People page (components/People.tsx).
/* eslint-disable @typescript-eslint/no-explicit-any */

import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { $, $$, button, calls, click, closeLibrary, folder, item, openLibrary, undo, until, world } from '../testing/libraryworld';
import { mock } from '../apimock';

vi.setConfig({ testTimeout: 40_000 });

const face = (id: number, sure = true) => ({ faceId: id, item: item(id, null), frameMs: 0, x: 0.1, y: 0.1, w: 0.2, h: 0.2, confidence: 50, sure });
const base = mock.call;
mock.call = async (cmd: string, a: any) => {
  const r = await base.call(mock, cmd, a);
  const status = { queued: 0, scanned: 4, faces: 4, failed: 0 };
  switch (cmd) {
    case 'library_folders': return (r as any[]).map((f) => ({ ...f, person: true }));
    case 'faces_review': return { people: [], unknown: [{ key: 1, faceIds: [1, 2, 3, 4], samples: [face(1)], photos: 4 }], unknownTotal: 1, hidden: [], merges: [], status };
    case 'faces_group': return [4, 3, 2, 1].map((id) => face(id, id < 4)).slice(a.skip, a.skip + a.take);
    case 'faces_said': return a.faceIds.map((id: number) => ({ id }));
    case 'faces_matches': return [];
    case 'faces_accept': return { named: 3, unsure: 1, moved: 0, tagged: 0 };
    default: return r;
  }
};

beforeEach(() => {
  world.folders = [folder(1, 'Anna')];
  world.items = [1, 2, 3, 4].map((id) => item(id, null));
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
