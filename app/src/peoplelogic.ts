// Small, testable pieces of the People page and people search.

import type { FolderCard, Suggestion } from './api';

/** Lower-case for matching names: Turkish İ/I/ı/i all match. */
export const foldName = (x: string) => x.toLocaleLowerCase('tr').replace(/ı/g, 'i').replace(/̇/g, '').trim();

/**
 * "Baran + Ayşe", "Baran & Ayşe", "Baran, Ayşe", "Baran and Ayşe" or
 * "Baran ve Ayşe": every part names a person folder → those people
 * (photos with all of them together). Null if any part isn't a person.
 */
export function peopleInText(text: string, folders: Pick<FolderCard, 'id' | 'name' | 'person'>[]): number[] | null {
  const parts = text.split(/\s*(?:\+|&|,|\band\b|\bve\b|\bund\b|\bet\b)\s*/i).map(foldName).filter(Boolean);
  if (parts.length < 2) return null;
  const people = folders.filter((f) => f.person);
  const ids: number[] = [];
  for (const p of parts) {
    const exact = people.filter((f) => foldName(f.name) === p);
    const start = exact.length ? exact : people.filter((f) => foldName(f.name).startsWith(p));
    if (start.length !== 1) return null;
    if (!ids.includes(start[0].id)) ids.push(start[0].id);
  }
  return ids.length >= 2 ? ids : null;
}

/** Those whose name has every word of `text` in it (all of them when it's empty). */
export function matching<T>(list: T[], text: string, nameOf: (x: T) => string): T[] {
  const words = foldName(text).split(/\s+/).filter(Boolean);
  return words.length ? list.filter((x) => words.every((w) => foldName(nameOf(x)).includes(w))) : list;
}

/** From here up (in percent) a face looks like somebody enough to be ticked by itself (faces.rs `confidence`). */
export const CLEARLY = 66;

/** Ticked faces: your own clicks win over the default (sure = ticked). */
export function ticks(list: Pick<Suggestion, 'faceId' | 'sure'>[], choices: Map<number, boolean>, allOn = false): { ticked: number[]; unticked: number[] } {
  const ticked: number[] = [];
  const unticked: number[] = [];
  for (const s of list) (choices.get(s.faceId) ?? (allOn || s.sure) ? ticked : unticked).push(s.faceId);
  return { ticked, unticked };
}

/** "Person 3" for the third unknown group shown. */
export const groupLabel = (index: number) => `Person ${index + 1}`;

/** "1 photo", "312 photos". */
export const photos = (n: number) => `${n.toLocaleString()} ${n === 1 ? 'photo' : 'photos'}`;

/** After naming a whole group: the faces the app doesn't learn from. */
export const unsureNote = (n: number | undefined) =>
  n ? ` ${n.toLocaleString()} ${n === 1 ? "face looks less like the others: the app checks it again" : 'faces look less like the others: the app checks them again'} by itself.` : '';

/** "Who is this?": the people offered. The very name typed first, then the best guesses, then names that begin like it. */
export function whoList<T extends Pick<FolderCard, 'id' | 'name'>>(people: T[], typed: string, likely: ReadonlyMap<number, number>): T[] {
  const t = foldName(typed);
  const rank = (f: T) => {
    const n = foldName(f.name);
    return !t ? 0 : n === t ? 2 : n.startsWith(t) ? 1 : 0;
  };
  return people.filter((f) => !t || foldName(f.name).includes(t))
    .sort((a, b) => Number(rank(b) === 2) - Number(rank(a) === 2) || (likely.get(b.id) ?? -1) - (likely.get(a.id) ?? -1) || rank(b) - rank(a) || a.name.localeCompare(b.name));
}

/** Where a new person's folder goes: where most people's folders are (null = the top level, also when it is a draw). */
export function homeOfPeople(people: Pick<FolderCard, 'id' | 'parentId'>[]): number | null {
  const ids = new Set(people.map((p) => p.id));
  const n = new Map<number | null, number>();
  // (Somebody kept inside another person's folder says nothing about the others.)
  for (const p of people) if (p.parentId == null || !ids.has(p.parentId)) n.set(p.parentId ?? null, (n.get(p.parentId ?? null) ?? 0) + 1);
  let best: number | null = null;
  for (const [at, count] of n) if (count > (n.get(best) ?? 0)) best = at;
  return best;
}

/** After a group was named: the one that came after it on the page and is still there. */
export function nextGroup<T extends { faceIds: number[] }>(before: T[], named: T, now: T[]): T | undefined {
  const after = before.slice(before.indexOf(named) + 1);
  for (const g of after) {
    const ids = new Set(g.faceIds);
    const still = now.find((x) => x.faceIds.some((id) => ids.has(id)));
    if (still) return still;
  }
  return undefined;
}
