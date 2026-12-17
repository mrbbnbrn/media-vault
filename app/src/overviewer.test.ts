import { describe, expect, it } from 'vitest';
import type { Item } from './api';
import { addresses, lookAgain, NO_CHANGES, notNever } from './overviewer';

const item = (id: number, more: Partial<Item> = {}) => ({ id, kind: 'image', width: 400, height: 300, size: 10, deletedAt: null, favourite: false, weight: 1, folderId: 1, ...more }) as Item;

describe('after the viewer over the river or the museum', () => {
  it('drops what was deleted there and brings it back after an undo', async () => {
    const items = [item(1), item(2), item(3)];
    const now = new Map([[1, item(1)], [2, item(2, { deletedAt: 5 })]]);
    const get = async (id: number) => now.get(id)!;
    const a = (await lookAgain(items, [1, 2], new Set(), NO_CHANGES, get))!;
    expect([...a.changes.gone]).toEqual([2]);
    expect(a.changed.size).toBe(0);
    now.set(2, item(2));
    const b = (await lookAgain(items, [2], new Set(), a.changes, get))!;
    expect(b.changes.gone.size).toBe(0);
    expect(await lookAgain(items, [1, 2], new Set(), b.changes, get)).toBeNull();
  });
  it('gives a turned picture new addresses (also one turned by 180°, whose shape stays), and the items follow', async () => {
    const items = [item(1), item(2)];
    const get = async (id: number) => (id === 1 ? item(1, { width: 300, height: 400, favourite: true, folderId: 9 }) : item(2));
    const r = (await lookAgain(items, [1, 2], new Set([2]), NO_CHANGES, get))!;
    expect([...r.changed].sort()).toEqual([1, 2]);
    expect(items[0]).toMatchObject({ width: 300, favourite: true, folderId: 9 });
    const url = addresses((id) => r.changes.ver.get(id));
    const plain = addresses(() => undefined);
    expect(url.full(1)).not.toBe(plain.full(1));
    expect(url.thumb(2)).not.toBe(plain.thumb(2));
    expect(url.full(3)).toBe(plain.full(3));
    const again = (await lookAgain(items, [], new Set([2]), r.changes, get))!;
    expect(again.changes.ver.get(2)).toBe(2);
  });
  it('one that cannot be asked about stays', async () => {
    expect(await lookAgain([item(1)], [1], new Set(), NO_CHANGES, () => Promise.reject(new Error('locked')))).toBeNull();
  });
});

describe('weight 0 means never', () => {
  it('is left out, unless everything has it', () => {
    const w = (id: number, weight: number) => ({ id, weight });
    expect(notNever([w(1, 1), w(2, 0), w(3, 5)]).map((x) => x.id)).toEqual([1, 3]);
    expect(notNever([w(1, 0), w(2, 0)]).map((x) => x.id)).toEqual([1, 2]);
    expect(notNever([])).toEqual([]);
  });
});
