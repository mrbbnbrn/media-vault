import { describe, expect, it } from 'vitest';
import type { Item } from './apitypes';
import { infoKeptBy, infoKeptText } from './infokept';
import { itemsOf } from './itemrows';

const item: Required<Item> = {
  id: 7, kind: 'video', name: 'a.mp4', ext: 'mp4', size: 5, width: 4, height: 3, durationMs: 9, favourite: true, weight: 2.5, thumb: 'ok', thumbV: 'v', importedAt: 1,
  folderId: 2, takenAt: 3, views: 6, lastViewedAt: 8, deletedAt: 10, preview: true, tiny: false, copyOf: 11, linked: true, note: 'n', resumeMs: 12, sketch: 's',
};

describe('items that come as rows', () => {
  it('are the same items, every field of them, in whatever order the fields come', () => {
    for (const fields of [Object.keys(item), Object.keys(item).reverse()] as (keyof Item)[][]) {
      expect(itemsOf({ fields, rows: [fields.map((f) => item[f])] })).toEqual([item]);
    }
    expect(itemsOf({ fields: [], rows: [] })).toEqual([]);
    expect(itemsOf([item])).toEqual([item]);
  });
});

describe('files that keep their camera info', () => {
  it('are counted by kind', () => {
    const kept = infoKeptBy(['a.HEIC', 'b.heic', 'c.mkv', 'd.jpg', 'e.mts', 'f', 'heic']);
    expect(kept).toEqual({ HEIC: 2, MKV: 1, MTS: 1 });
    expect(infoKeptText(kept)).toBe('4 files still hold their camera info (HEIC, MKV, MTS): that kind can’t be cleaned');
    expect(infoKeptText({ MKV: 1 })).toContain('1 file still holds its camera info (MKV)');
    expect([infoKeptText({}), infoKeptText(undefined)]).toEqual([null, null]);
  });
});
