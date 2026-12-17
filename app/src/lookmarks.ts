// Look-alikes: which pictures are marked for the trash. The best of each group
// (the first) never is; the others are, except those you unmarked: they stay
// unmarked however often the groups are worked out again (new fingerprints,
// another sensitivity, something deleted or undone), until "Reset marks".

import { onVaultClosed } from './vaultclosed';

const kept = new Set<number>();
onVaultClosed(() => kept.clear());

/** Marked or unmarked by hand. */
export function noteMark(id: number, marked: boolean) {
  if (marked) kept.delete(id);
  else kept.add(id);
}

/** "Reset marks": everything but the best of each group again. */
export const resetMarks = () => kept.clear();

type Groups = readonly (readonly { id: number }[])[];

/** What a fresh set of groups starts out with. */
export const startMarks = (groups: Groups): Set<number> =>
  new Set(groups.flatMap((g) => g.slice(1).map((i) => i.id).filter((id) => !kept.has(id))));

/** The groups without what has gone (to the trash); one picture on its own is no group any more. */
export function stillThere<T extends { id: number }>(groups: T[][], here: ReadonlySet<number>): T[][] {
  if (groups.every((g) => g.every((i) => here.has(i.id)))) return groups;
  return groups.map((g) => g.filter((i) => here.has(i.id))).filter((g) => g.length > 1);
}

/** Marks on pictures that don't show any more come off (the marked ones are what Delete takes, so you must see them). */
export function onlyVisible(marked: ReadonlySet<number>, groups: Groups): Set<number> | null {
  if (!marked.size) return null;
  const shown = new Set(groups.flatMap((g) => g.map((i) => i.id)));
  const rest = [...marked].filter((id) => shown.has(id));
  return rest.length === marked.size ? null : new Set(rest);
}
