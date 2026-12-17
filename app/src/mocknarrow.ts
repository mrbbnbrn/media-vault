// The browser preview's and the tests' stand-in for narrow.rs: does an item fit
// the Filter button's choices? Nothing here runs in the real app.

import type { Item, Narrow, Span } from './api';

const inside = (s: Span | undefined, v: number) => !s || ((s[0] == null || v >= s[0]) && (s[1] == null || v < s[1]));

/** `tagged`: it has a tag, its own or a folder's. */
export function fits(i: Item, n: Narrow | undefined, tagged: boolean): boolean {
  if (!n) return true;
  const [w, h] = [i.width ?? 0, i.height ?? 0];
  const square = Math.abs(w - h) * 20 <= Math.max(w, h);
  const shape = !w || !h ? null : square ? 'square' : h > w ? 'upright' : 'sideways';
  const weight = i.weight <= 0 ? 'never' : i.weight < 1 ? 'less' : i.weight === 1 ? 'usual' : 'more';
  return (!n.kinds?.length || n.kinds.includes(i.kind))
    && (n.favourite == null || i.favourite === n.favourite)
    && !(n.untagged && tagged)
    && !(n.noted && !i.note)
    && (n.opened == null || i.views > 0 === n.opened)
    && (!n.shape || shape === n.shape)
    && (!n.weight || weight === n.weight)
    && inside(n.size, i.size)
    && (!n.length || ((i.durationMs ?? 0) > 0 && inside(n.length, i.durationMs!)))
    && inside(n.taken, i.takenAt);
}
