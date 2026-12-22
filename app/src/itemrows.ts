// Many items at once come from the library as rows: the names of the fields once, then only their values (library.rs
// `Rows`). For a big vault that is half as much to send and a quarter of the time to read.

import type { Item } from './apitypes';

export interface ItemRows { fields: (keyof Item)[]; rows: unknown[][] }

/** Rows as items (the browser demo and the tests answer with items already). */
export function itemsOf(x: ItemRows | Item[]): Item[] {
  if (!x || Array.isArray(x)) return x as Item[];
  const at = Object.fromEntries(x.fields.map((f, i) => [f, i])) as Record<keyof Item, number>;
  const { id, kind, name, ext, size, width, height, durationMs, favourite, weight, thumb, thumbV, importedAt, folderId, takenAt, views, lastViewedAt, deletedAt,
    preview, tiny, copyOf, linked, note, resumeMs, sketch } = at;
  // (Written out: an object made field by field in a loop is many times slower.)
  return x.rows.map((r) => ({
    id: r[id], kind: r[kind], name: r[name], ext: r[ext], size: r[size], width: r[width], height: r[height], durationMs: r[durationMs], favourite: r[favourite],
    weight: r[weight], thumb: r[thumb], thumbV: r[thumbV], importedAt: r[importedAt], folderId: r[folderId], takenAt: r[takenAt], views: r[views],
    lastViewedAt: r[lastViewedAt], deletedAt: r[deletedAt], preview: r[preview], tiny: r[tiny], copyOf: r[copyOf], linked: r[linked], note: r[note],
    resumeMs: r[resumeMs], sketch: r[sketch],
  }) as Item);
}
