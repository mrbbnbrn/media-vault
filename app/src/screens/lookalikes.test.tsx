// The look-alikes page (components/LookAlikes.tsx): what starts out marked, "store once", and the question before deleting.
/* eslint-disable @typescript-eslint/no-explicit-any */

import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { $, $$, button, calls, click, closeLibrary, folder, item, openLibrary, until, world } from '../testing/libraryworld';
import { mock } from '../apimock';
import { resetMarks } from '../lookmarks';

vi.setConfig({ testTimeout: 40_000 });

let exact: number[][] = [];
let alike: number[][] = [];
const base = mock.call;
const groups = (x: number[][]) => structuredClone(x.map((g) => g.map((id) => world.items.find((i) => i.id === id)!)));
mock.call = async (cmd: string, a: any) => {
  const r = await base.call(mock, cmd, a);
  switch (cmd) {
    case 'exact_groups': return groups(exact);
    case 'similar_groups': return groups(alike);
    case 'similar_status': return { total: 5, done: 5 };
    case 'store_items_once': {
      const n = a.groups.reduce((s: number, g: number[]) => s + g.length - 1, 0);
      exact = [];
      return { items: n, bytes: n * 1000, left: 0, stopped: false };
    }
    default: return r;
  }
};

beforeEach(() => {
  world.folders = [folder(1, 'Autumn'), folder(2, 'Trees')];
  world.items = [item(11, 1), item(12, 2), item(13, 1), item(14, 1, { favourite: true }), item(15, 1)];
  exact = [[11, 12, 13]];
  alike = [[14, 15, 11, 12]];
});
afterEach(() => {
  resetMarks();
  closeLibrary();
});

const marked = () => $$('.look-tile.marked').length;
const level = async (name: string) => {
  await click(button(name));
  await until(() => $$('.look-tile').length, 'the groups');
};

it('exact copies in two folders are both kept, with their folder on the tile, and can be stored once', async () => {
  await openLibrary({ kind: 'lookalikes', folder: null } as any);
  await level('Exact copies');
  await until(() => $$('.look-tile').length === 3, 'the exact copies');
  expect($$('.look-at').map((e) => e.textContent)).toEqual(['Autumn', 'Trees', 'Autumn']);
  expect($$('.look-tile').map((t) => / marked/.test(t.className))).toEqual([false, false, true]);
  await click(button('store once'));
  await until(() => calls('store_items_once').length, 'it is asked for');
  expect(calls('store_items_once')[0][1].groups).toEqual([[11, 12]]);
  await until(() => !$$('.look-tile').length, 'the page looks again');
  expect($('.msg-stack')?.textContent ?? $$('.msg-text').map((e) => e.textContent).join()).toContain('still in its folder');
});

it('Normal marks neither favourites nor the other folder’s copy; Loose marks nothing', async () => {
  alike = [[15, 14, 11, 12]];
  await openLibrary({ kind: 'lookalikes', folder: null } as any);
  await level('Normal');
  await until(() => $$('.look-tile').length === 4, 'the look-alikes');
  expect($$('.look-tile').map((t) => / marked/.test(t.className))).toEqual([false, false, false, false]);
  await level('Loose');
  expect(marked()).toBe(0);
});

it('the question before deleting says that a favourite is among them', async () => {
  await openLibrary({ kind: 'lookalikes', folder: null } as any);
  await level('Normal');
  await until(() => $$('.look-tile').length === 4, 'the look-alikes');
  await click($$('.look-tile')[0]);
  await until(() => marked() > 0, 'it is marked');
  await click(button('to the trash'));
  await until(() => $('[role="dialog"]'), 'the question');
  expect($('[role="dialog"]').textContent).toContain('is a favourite');
});
