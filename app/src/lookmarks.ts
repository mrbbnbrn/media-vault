// Look-alikes: which pictures are marked for the trash. The best of each group
// (the first) never is, nor a favourite, nor an exact copy kept in another
// folder; the others are, except those you unmarked: they stay unmarked however
// often the groups are worked out again (new fingerprints, another sensitivity,
// something deleted or undone), until "Reset marks". On "Loose", where chance
// alone makes pictures look alike, nothing starts out marked.

import { plural } from './undo';
import { onVaultClosed } from './vaultclosed';

const kept = new Set<number>();
onVaultClosed(() => kept.clear());

/** Marked or unmarked by hand. */
export function noteMark(id: number, marked: boolean) {
  if (marked) kept.delete(id);
  else kept.add(id);
}

/** "Reset marks": what each group starts out with again. */
export const resetMarks = () => kept.clear();

interface Look { id: number; favourite: boolean; folderId: number | null }
type Groups = readonly (readonly Look[])[];

/** What a fresh set of groups starts out with. `same`: which exact copy an item is (the same answer for the same file; null: none). */
export function startMarks(groups: Groups, how: { loose?: boolean; same?: (id: number) => number | null | undefined } = {}): Set<number> {
  const out = new Set<number>();
  if (how.loose) return out;
  for (const g of groups) {
    for (const [k, i] of g.entries()) {
      if (k === 0 || i.favourite || kept.has(i.id)) continue;
      const file = how.same?.(i.id);
      const copies = file == null ? [] : g.filter((x) => how.same!(x.id) === file);
      // The same picture in several folders is meant to be there: one stays in each.
      const inTwo = copies.some((x) => x.folderId !== i.folderId);
      if (inTwo && copies.find((x) => x.folderId === i.folderId) === i) continue;
      out.add(i.id);
    }
  }
  return out;
}

/** What the question before deleting says about the marked ones ('' = nothing special). */
export function markedNote(groups: Groups, marked: ReadonlySet<number>): string {
  let [hearts, elsewhere, whole] = [0, 0, 0];
  for (const g of groups) {
    const left = g.filter((i) => !marked.has(i.id));
    const homes = new Set(left.map((i) => i.folderId));
    hearts += g.filter((i) => marked.has(i.id) && i.favourite).length;
    if (left.length) elsewhere += g.filter((i) => marked.has(i.id) && !homes.has(i.folderId)).length;
    else whole += 1;
  }
  return [
    hearts && `${plural(hearts, 'is a favourite', 'are favourites')}`,
    elsewhere && `${plural(elsewhere, 'is in a folder', 'are in a folder')} where no copy stays`,
    whole && `in ${plural(whole, 'group')} nothing is kept at all`,
  ].filter(Boolean).join(', ');
}

/** "Keep in every folder, store once": the exact copies that aren't marked, where there are two or more; and the space that frees. */
export function toStoreOnce(groups: readonly (readonly (Look & { size: number })[])[], marked: ReadonlySet<number>): { groups: number[][]; bytes: number } {
  const sets = groups.map((g) => g.filter((i) => !marked.has(i.id))).filter((g) => g.length > 1);
  return { groups: sets.map((g) => g.map((i) => i.id)), bytes: sets.reduce((a, g) => a + g.slice(1).reduce((b, i) => b + i.size, 0), 0) };
}

/** The groups without what has gone (to the trash); one picture on its own is no group any more. */
export function stillThere<T extends { id: number }>(groups: T[][], here: ReadonlySet<number>): T[][] {
  if (groups.every((g) => g.every((i) => here.has(i.id)))) return groups;
  return groups.map((g) => g.filter((i) => here.has(i.id))).filter((g) => g.length > 1);
}

/** Marks on pictures that don't show any more come off (the marked ones are what Delete takes, so you must see them). */
export function onlyVisible(marked: ReadonlySet<number>, groups: readonly (readonly { id: number }[])[]): Set<number> | null {
  if (!marked.size) return null;
  const shown = new Set(groups.flatMap((g) => g.map((i) => i.id)));
  const rest = [...marked].filter((id) => shown.has(id));
  return rest.length === marked.size ? null : new Set(rest);
}
