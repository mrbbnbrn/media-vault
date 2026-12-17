// Putting tags on things and taking them off, the same way everywhere (the tag window, the
// viewer's info panel, quick sort): each can be undone, and a tag that was gone meanwhile
// comes back with its colour.

import { api, type FolderCard } from './api';
import { fold } from './text';
import { plural, type Did } from './undo';

/** "#sun, sea side,  sun" → ["sun", "sea side"] (like the library keeps them). */
export function splitTags(text: string): string[] {
  const out = new Map<string, string>();
  for (const part of text.split(',')) {
    const t = part.trim().replace(/^#+/, '').split(/\s+/).filter(Boolean).join(' ');
    if (t && !out.has(t.toLowerCase())) out.set(t.toLowerCase(), t);
  }
  return [...out.values()];
}

const quoted = (tags: string[]) => `“${tags.join('”, “')}”`;
function checkLength(tags: string[]) {
  if (tags.some((t) => [...t].length > 80)) throw new Error('A tag can have 80 letters at most.');
}

export interface TagOption { name: string; fresh?: boolean }

/**
 * What Enter could add for what is typed: the tag called that, tags that start with it, tags with it
 * in them, and last a new tag. `has`: tags everything has already (in lower case): not offered.
 */
export function tagOptions(all: readonly { name: string }[], typed: string, has: ReadonlySet<string>): TagOption[] {
  const [one, ...more] = splitTags(typed);
  if (!one || more.length) return [];
  const q = fold(one);
  const rank = (name: string) => {
    const n = fold(name);
    return n === q ? 0 : n.startsWith(q) ? 1 : n.includes(q) ? 2 : 3;
  };
  const hits = all.filter((t) => !has.has(t.name.toLowerCase()))
    .map((t, i) => [rank(t.name), i, t.name] as const).filter(([r]) => r < 3).sort((a, b) => a[0] - b[0] || a[1] - b[1])
    .slice(0, 12).map(([, , name]): TagOption => ({ name }));
  const there = has.has(one.toLowerCase()) || all.some((t) => t.name.toLowerCase() === one.toLowerCase());
  return there ? hits : [...hits, { name: one, fresh: true }];
}

/** The tags used last, newest first (kept in the vault). */
export async function recentTags(): Promise<string[]> {
  try {
    const v: unknown = JSON.parse((await api.uiGet('recentTags')) ?? '[]');
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : [];
  } catch {
    return [];
  }
}
let saving: Promise<unknown> = Promise.resolve();
/** These were put on or taken off: on top of "Used last" in the tag window. */
export function tagsUsed(tags: string[]) {
  saving = saving.then(async () => {
    const now = new Set(tags.map((t) => t.toLowerCase()));
    const next = [...tags, ...(await recentTags()).filter((t) => !now.has(t.toLowerCase()))].slice(0, 16);
    await api.uiSet('recentTags', JSON.stringify(next));
  }).catch(() => {});
  return saving;
}

/** Tags on these items. */
export async function putTags(ids: number[], tags: string[], did: Did) {
  checkLength(tags);
  const added = (await api.tagItems(ids, tags)).filter(([, on]) => on.length);
  if (added.length) {
    did(`Tagged ${plural(new Set(added.flatMap(([, on]) => on)).size, 'item')} ${quoted(added.map(([t]) => t))}`, async () => {
      for (const [t, on] of added) await api.untagItems(on, t);
    }, async () => {
      for (const [t, on] of added) await api.tagItems(on, [t]);
    });
  }
  await tagsUsed(tags);
}

const colorNow = async (tag: string) => (await api.tagList().catch(() => [])).find((t) => t.name.toLowerCase() === tag.toLowerCase())?.color ?? null;

/** A tag off these items (`color`: the colour it has, given back by the undo; looked up when left out). */
export async function dropTag(ids: number[], tag: string, color: string | null | undefined, did: Did) {
  color = color === undefined ? await colorNow(tag) : color;
  const had = await api.untagItems(ids, tag);
  if (had.length) {
    did(`Took the tag ${quoted([tag])} off ${plural(had.length, 'item')}`, async () => {
      await api.tagItems(had, [tag]);
      if (color) await api.setTagColor(tag, color);
    }, () => api.untagItems(had, tag));
  }
  await tagsUsed([tag]);
}

/** Tags on a folder (everything inside counts as tagged). */
export async function putFolderTags(f: FolderCard, tags: string[], did: Did) {
  checkLength(tags);
  // (The library says which are new: the card on screen may be older than the last change.)
  const fresh = await api.tagFolder(f.id, tags);
  if (fresh.length) {
    did(`Tagged the folder “${f.name}” ${quoted(fresh)}`, async () => {
      for (const t of fresh) await api.untagFolder(f.id, t);
    }, () => api.tagFolder(f.id, fresh));
  }
  await tagsUsed(tags);
}

export async function dropFolderTag(f: FolderCard, tag: string, color: string | null | undefined, did: Did) {
  color = color === undefined ? await colorNow(tag) : color;
  await api.untagFolder(f.id, tag);
  did(`Took the tag ${quoted([tag])} off the folder “${f.name}”`, async () => {
    await api.tagFolder(f.id, [tag]);
    if (color) await api.setTagColor(tag, color);
  }, () => api.untagFolder(f.id, tag));
  await tagsUsed([tag]);
}
