// What the viewer changed while it was open over the river or the museum: items
// deleted there leave, turned ones load again. Only the items it showed are
// looked at (one by one, by id), so it never reads the whole library.

import { api, mediaUrl, thumbUrl, type Item } from './api';

/** The items that left, and a number per changed item for its addresses (so its new picture is loaded). */
export interface Changes {
  gone: ReadonlySet<number>;
  ver: ReadonlyMap<number, number>;
}
export const NO_CHANGES: Changes = { gone: new Set(), ver: new Map() };

/** The most items looked at after one visit (a long slideshow: the last ones). */
const MOST = 400;

/** Its file or shape is another one now (turned, or turned back). */
const another = (a: Item, b: Item) => a.width !== b.width || a.height !== b.height || a.size !== b.size || (a.thumbV ?? '') !== (b.thumbV ?? '');

/**
 * Looks again at the items the viewer showed (`seen`), and those whose file it replaced (`turned`).
 * `items` follow in place (favourite, weight, folder, shape). Null when nothing left or was turned.
 */
export async function lookAgain(items: Item[], seen: Iterable<number>, turned: ReadonlySet<number>, before: Changes, get: (id: number) => Promise<Item> = api.getItem): Promise<{ changes: Changes; changed: Set<number> } | null> {
  const ids = [...new Set([...seen, ...turned])].slice(-MOST);
  const byId = new Map(items.map((i) => [i.id, i]));
  const gone = new Set(before.gone);
  const ver = new Map(before.ver);
  const changed = new Set<number>();
  let left = false;
  for (let i = 0; i < ids.length; i += 8) {
    await Promise.all(ids.slice(i, i + 8).map(async (id) => {
      // (One that can't be asked about stays as it was.)
      const now = await get(id).catch(() => null);
      const was = byId.get(id);
      if (!now) return;
      const isGone = now.deletedAt != null;
      if (isGone !== gone.has(id)) {
        left = true;
        if (isGone) gone.add(id);
        else gone.delete(id);
      }
      if (turned.has(id) || (was && another(was, now))) {
        changed.add(id);
        ver.set(id, (ver.get(id) ?? 0) + 1);
      }
      if (was) Object.assign(was, now);
    }));
  }
  return left || changed.size ? { changes: { gone, ver }, changed } : null;
}

/** An item's addresses, new after it was changed. */
export const addresses = (ver: (id: number) => number | undefined) => ({
  thumb: (id: number) => thumbUrl(id, ver(id) != null ? `o${ver(id)}` : null),
  full: (id: number) => (ver(id) != null ? `${mediaUrl(id)}?r=o${ver(id)}` : mediaUrl(id)),
});

/** For the river and a random journey: weight 0 means "never" (unless everything here has it). */
export function notNever<T extends { weight: number }>(items: T[]): T[] {
  const some = items.filter((i) => !(i.weight <= 0));
  return some.length ? some : items;
}
