// Browser preview only (no Tauri): a small sample library with folders,
// people, faces and tags, so the sidebar, folder sorting, the slot machine,
// look-alikes, "Find similar" and "Why is this here?" can be tried and
// screenshotted. Turned on by
// opening the page with ?demo. Nothing here runs in the real app.

import { fold } from './text';
import { fits } from './mocknarrow';
import type { Explanation, FolderCard, Item, ItemFilter, Kind, SlotData, Viewed } from './api';

export const NOT_DEMO = Symbol('not demo');

interface DFolder { id: number; name: string; parentId: number | null; order: number; createdAt: number; pinned: boolean; person: boolean; tags: string[] }
interface DItem extends Item { tags: string[]; faces: number[] }

const DAY = 86_400;
const T0 = 1_700_000_000;

const folders: DFolder[] = [
  { id: 1, name: 'People', parentId: null, order: 0, createdAt: T0, pinned: false, person: false, tags: [] },
  { id: 2, name: 'Bahar', parentId: 1, order: 0, createdAt: T0 + 2 * DAY, pinned: false, person: true, tags: [] },
  { id: 3, name: 'Deniz', parentId: 1, order: 0, createdAt: T0 + 3 * DAY, pinned: false, person: true, tags: [] },
  { id: 4, name: 'Holidays', parentId: null, order: 0, createdAt: T0 + 10 * DAY, pinned: false, person: false, tags: ['travel'] },
  { id: 5, name: 'Antalya 2023', parentId: 4, order: 0, createdAt: T0 + 40 * DAY, pinned: true, person: false, tags: [] },
  { id: 6, name: 'Kapadokya', parentId: 4, order: 0, createdAt: T0 + 20 * DAY, pinned: false, person: false, tags: [] },
  { id: 7, name: 'Pets', parentId: null, order: 0, createdAt: T0 + 5 * DAY, pinned: true, person: false, tags: [] },
  { id: 8, name: 'Ödev 10', parentId: null, order: 0, createdAt: T0 + 60 * DAY, pinned: false, person: false, tags: [] },
  { id: 9, name: 'ödev 2', parentId: null, order: 0, createdAt: T0 + 50 * DAY, pinned: false, person: false, tags: [] },
  { id: 10, name: 'Screenshots', parentId: null, order: 0, createdAt: T0 + 70 * DAY, pinned: false, person: false, tags: [] },
  { id: 11, name: 'zeynep’s wedding', parentId: null, order: 0, createdAt: T0 + 30 * DAY, pinned: false, person: false, tags: [] },
  { id: 13, name: 'Received from phone', parentId: null, order: 0, createdAt: T0 + 90 * DAY, pinned: false, person: false, tags: [] },
  // A person folder with a subfolder (the compact sidebar draws those as a folder shape).
  { id: 12, name: 'Beach days', parentId: 2, order: 0, createdAt: T0 + 80 * DAY, pinned: false, person: false, tags: [] },
];

const WORDS = ['sunset', 'beach', 'balloon', 'cave', 'boat', 'dinner', 'cat', 'dog', 'portrait', 'market', 'İstanbul', 'köprü'];
const items: DItem[] = [];
const rivervideos = typeof location !== 'undefined' && /[?&]rivervideos\b/.test(location.search);
{
  // [folder, how many, tags, faces]
  const plan: [number | null, number, string[], number[]][] = [
    [2, 6, [], [2]], [3, 5, [], [3]], [12, 3, [], [2]], [5, 16, ['sea'], []], [6, 10, ['balloon'], []], [7, 9, ['cat'], []],
    [8, 3, [], []], [9, 2, [], []], [10, 12, [], []], [11, 8, ['wedding'], []], [null, 4, [], []],
  ];
  let id = 1;
  for (const [folder, n, tags, faces] of plan) {
    for (let k = 0; k < n; k++) {
      const w = WORDS[(id * 7) % WORDS.length];
      const kind: Kind = id % 9 === 0 ? 'video' : id % 11 === 0 ? 'gif' : 'image';
      // People turn up in the holiday and wedding pictures too.
      const f = [...faces, ...(folder === 5 && k % 3 === 0 ? [2] : []), ...(folder === 11 && k % 2 === 0 ? [2] : []), ...(folder === 6 && k % 4 === 1 ? [3] : [])];
      items.push({
        id, kind, name: `${w} ${String(id).padStart(3, '0')}.${kind === 'video' ? 'mp4' : kind === 'gif' ? 'gif' : 'jpg'}`, ext: kind === 'video' ? 'mp4' : 'jpg',
        size: 200_000 + ((id * 7919) % 50) * 90_000, width: 1600, height: id % 3 ? 1200 : 2000, durationMs: kind === 'video' ? 42_000 : null,
        favourite: id % 5 === 0, weight: 1, thumb: 'ok', importedAt: T0 + id * DAY, folderId: folder, takenAt: T0 + id * DAY, views: id % 4,
        // (Looked at over the last two weeks.)
        lastViewedAt: id % 4 ? Math.floor(Date.now() / 1000) - ((id * 37) % 330) * 3600 : null,
        // `&rivervideos`: demo videos say they have a frame strip and a tiny clip (to try the river's video previews).
        deletedAt: null, preview: kind === 'video' && rivervideos, tiny: kind === 'video' && rivervideos, copyOf: null, linked: false, note: id % 13 === 0 ? 'the sunset boat trip' : null, resumeMs: null,
        tags: [...tags, ...(id % 6 === 0 ? ['sunset'] : [])], faces: f,
      });
      id++;
    }
  }
}
{
  // Received from the phone: originals the window can't show (kept as they are, a calm
  // placeholder tile) and the playable copy made next to one of them (transfer/playable.rs).
  const base = items[0];
  const at = T0 + 90 * DAY;
  const one = (id: number, name: string, kind: Kind, ext: string, thumb: Item['thumb'], extra: Partial<DItem> = {}): DItem => ({
    ...base, id, name, kind, ext, thumb, folderId: 13, importedAt: at + id, takenAt: at, favourite: false, views: 0, note: null,
    durationMs: kind === 'video' ? 12_000 : null, preview: false, tiny: false, tags: [], faces: [], ...extra,
  });
  items.push(
    one(901, 'IMG_0101.HEIC', 'image', 'heic', 'failed', { size: 2_400_000, width: null, height: null }),
    one(902, 'IMG_0101.jpg', 'image', 'jpg', 'ok', { size: 1_900_000 }),
    one(903, 'VID_0102.MOV', 'video', 'mov', 'failed', { size: 31_000_000, width: null, height: null, durationMs: null }),
    one(904, 'IMG_0103.jpg', 'image', 'jpg', 'ok'),
    // Music (plays in its own player) and other files (kept; opening shows their info and Export).
    one(905, 'Evening walk.mp3', 'audio', 'mp3', 'failed', { size: 4_800_000, width: null, height: null, durationMs: 214_000 }),
    one(906, 'Sea sounds.flac', 'audio', 'flac', 'failed', { size: 26_000_000, width: null, height: null }),
    one(907, 'Tax report 2026.docx', 'file', 'docx', 'failed', { size: 84_000, width: null, height: null }),
    one(908, 'Old phone backup.zip', 'file', 'zip', 'failed', { size: 312_000_000, width: null, height: null }),
  );
}
const ui = new Map<string, string>();
let nextFolder = 100;
// Folder banners and notes (one sample banner on "Antalya 2023").
const banners = new Map<number, { media: number; y: number }>([[5, { media: items.find((i) => i.folderId === 5 && i.kind === 'image')!.id, y: 0.42 }]]);
// Chosen covers and their framing (Adjust cover…).
const chosenCovers = new Map<number, number | null>();
const coverFrames = new Map<number, NonNullable<FolderCard['coverPos']>>();
/** Folders left out of the river, picks and memories. */
const leftOut = new Set<number>([10]);
const notes = new Map<number, string>([[5, 'Two weeks by the sea in August: boat trips, old town walks and far too much baklava.']]);

const kidsOf = (id: number | null) => folders.filter((f) => f.parentId === id);
function below(id: number): number[] {
  return [id, ...kidsOf(id).flatMap((k) => below(k.id))];
}
function chain(id: number | null): DFolder[] {
  const out: DFolder[] = [];
  let cur = folders.find((f) => f.id === id);
  while (cur) {
    out.unshift(cur);
    cur = folders.find((f) => f.id === cur!.parentId);
  }
  return out;
}
/** Where it was set that this folder stays out: itself, or the nearest folder around it (leftout.rs). */
const leftOutAt = (id: number | null) => chain(id).reverse().find((f) => leftOut.has(f.id))?.id ?? null;
const effTags = (it: DItem) => [...it.tags, ...chain(it.folderId).flatMap((f) => f.tags)].map((t) => t.toLowerCase());
const isPerson = (it: DItem, p: number) => (it.folderId != null && below(p).includes(it.folderId)) || it.faces.includes(p);

function cards(): FolderCard[] {
  const out: FolderCard[] = [];
  const walk = (parent: number | null, path: { id: number; name: string }[]) => {
    const kids = kidsOf(parent).sort((a, b) => a.order - b.order || a.name.localeCompare(b.name));
    for (const f of kids) {
      const inside = items.filter((i) => i.folderId != null && below(f.id).includes(i.folderId));
      const cover = chosenCovers.get(f.id) ?? (f.person ? items.filter((i) => isPerson(i, f.id)) : inside)[0]?.id ?? null;
      const coverKind = items.find((i) => i.id === cover)?.kind ?? null;
      out.push({
        id: f.id, name: f.name, parentId: f.parentId, path, depth: path.length, items: inside.length,
        directItems: items.filter((i) => i.folderId === f.id).length, subfolders: kidsOf(f.id).length,
        cover, coverKind, coverPos: coverFrames.get(f.id) ?? null, tags: f.tags, pinned: f.pinned, color: null, emoji: null, person: f.person,
        leftOut: leftOutAt(f.id),
        samples: inside.slice(1, 3).map((i) => i.id), note: notes.get(f.id) ?? null, createdAt: f.createdAt, bytes: inside.reduce((a, i) => a + i.size, 0),
      });
      walk(f.id, [...path, { id: f.id, name: f.name }]);
    }
  };
  walk(null, []);
  return out;
}

function query(f: ItemFilter): DItem[] {
  let list = items.filter((i) => (f.trash ? i.deletedAt != null : i.deletedAt == null));
  if (f.folder !== undefined || f.folders?.length) {
    const ids = new Set<number>();
    const add = (id: number) => (f.recursive ? below(id) : [id]).forEach((x) => ids.add(x));
    if (f.folder != null) add(f.folder);
    f.folders?.forEach(add);
    const top = f.folder === null;
    if (!(top && f.recursive)) list = list.filter((i) => (top && i.folderId == null) || (i.folderId != null && ids.has(i.folderId)));
  }
  if (f.favouritesOnly) list = list.filter((i) => i.favourite);
  if (f.kinds?.length) list = list.filter((i) => f.kinds!.includes(i.kind));
  for (const t of f.tags ?? []) list = list.filter((i) => effTags(i).includes(t.toLowerCase()));
  for (const p of f.people ?? []) list = list.filter((i) => isPerson(i, p));
  for (const n of (f.names ?? []).map((x) => fold(x.trim())).filter(Boolean)) list = list.filter((i) => fold(`${i.name} ${i.note ?? ''}`).includes(n));
  if (f.ids) list = list.filter((i) => f.ids!.includes(i.id));
  if (f.surprise) {
    const asked = [...(f.folder != null ? [f.folder] : []), ...(f.folders ?? []), ...(f.people ?? [])];
    const inside = new Set(asked.flatMap(below));
    list = list.filter((i) => {
      const at = leftOutAt(i.folderId);
      return at == null || (inside.has(i.folderId!) && (asked.includes(at) || !inside.has(at)));
    });
  }
  list = list.filter((i) => fits(i, f.narrow, effTags(i).length > 0));
  if (f.viewed) return list.filter((i) => i.lastViewedAt != null).sort((a, b) => b.lastViewedAt! - a.lastViewedAt! || b.id - a.id).slice(0, 5000);
  return [...list].sort((a, b) => b.importedAt - a.importedAt);
}

function ranges(text: string, word: string): [number, number][] {
  const chars = Array.from(text);
  const w = Array.from(fold(word));
  const low = chars.map((c) => fold(c));
  const out: [number, number][] = [];
  for (let i = 0; i + w.length <= low.length; i++) {
    if (w.every((c, k) => low[i + k] === c)) {
      out.push([i, i + w.length]);
      i += w.length - 1;
    }
  }
  return out;
}

function explain(id: number, f: ItemFilter): Explanation {
  const it = items.find((i) => i.id === id)!;
  const path = chain(it.folderId).map((x) => x.name);
  const names = (f.names ?? []).filter((n) => fold(n.trim())).map((n) => ({
    word: n.trim(), found: fold(`${it.name} ${it.note ?? ''}`).includes(fold(n.trim())),
    inName: ranges(it.name, n.trim()), inNote: it.note ? ranges(it.note, n.trim()) : [], inFolderPath: fold(path.join(' ')).includes(fold(n.trim())),
  }));
  const tags = (f.tags ?? []).map((t) => ({
    tag: t, found: effTags(it).includes(t.toLowerCase()), own: it.tags.some((x) => x.toLowerCase() === t.toLowerCase()),
    fromFolders: chain(it.folderId).filter((c) => c.tags.some((x) => x.toLowerCase() === t.toLowerCase())).map((c) => c.name),
  }));
  const people = (f.people ?? []).map((p) => {
    const inFolder = it.folderId != null && below(p).includes(it.folderId);
    const faces = it.faces.filter((x) => x === p).length;
    return { id: p, name: folders.find((x) => x.id === p)?.name ?? 'someone', found: inFolder || faces > 0, inFolder, faces };
  });
  const filters: Explanation['filters'] = [{ filter: 'trash', passed: true, wants: 'not in the trash', has: 'not in the trash' }];
  if (f.kinds?.length) filters.push({ filter: 'kind', passed: f.kinds.includes(it.kind), wants: f.kinds.map((k) => `${k}s`).join(' or '), has: `a ${it.kind}` });
  const matched = query({ ...f, folder: undefined }).some((x) => x.id === id);
  return { item: it, matched, folderPath: path, names, tags, people, filters };
}

function slotData(folder: number | null): SlotData {
  const pool = query({ folder, recursive: true }).filter((i) => i.kind !== 'text' && i.kind !== 'pdf');
  const groups: SlotData['groups'] = [];
  for (const p of folders.filter((x) => x.person)) {
    const ids = pool.filter((i) => isPerson(i, p.id)).map((i) => i.id);
    if (ids.length >= 2) groups.push({ kind: 'person', key: String(p.id), label: p.name, items: ids });
  }
  const tags = new Set(pool.flatMap(effTags));
  for (const t of tags) {
    const ids = pool.filter((i) => effTags(i).includes(t)).map((i) => i.id);
    if (ids.length >= 2) groups.push({ kind: 'tag', key: t, label: t, items: ids });
  }
  return { items: pool, groups };
}

/** Answer a command from the sample library, or NOT_DEMO to fall through. */
export function demoCall(cmd: string, a: Record<string, unknown>): unknown {
  switch (cmd) {
    // ?demo&tool: pretend the video tool is installed (to look at its dialogs).
    case 'video_tool_info':
      return /[?&]tool\b/.test(location.search) ? { available: true, version: 'demo' } : NOT_DEMO;
    case 'library_folders':
      return cards();
    case 'folder_view': {
      const id = a.folder as number | null;
      const all = cards();
      return { folder: all.find((f) => f.id === id) ?? null, subfolders: all.filter((f) => f.parentId === id), items: query({ folder: id }) };
    }
    case 'query_items':
      return query(a.filter as ItemFilter);
    case 'count_items':
      return query(a.filter as ItemFilter).length;
    case 'mark_viewed':
      for (const it of items) if (it.id === a.id) Object.assign(it, { views: it.views + 1, lastViewedAt: Math.floor(Date.now() / 1000) });
      return;
    case 'viewed_forget': {
      const hit = items.filter((i) => (i.lastViewedAt != null || (a.everything && (i.views || i.resumeMs != null))) && (!a.ids || (a.ids as number[]).includes(i.id)));
      const was = hit.map((i): Viewed => ({ id: i.id, at: i.lastViewedAt ?? null, views: a.everything ? i.views : 0, resumeMs: a.everything ? i.resumeMs : null }));
      for (const it of hit) Object.assign(it, a.everything ? { lastViewedAt: null, views: 0, resumeMs: null } : { lastViewedAt: null });
      return was;
    }
    case 'viewed_restore':
      for (const w of a.was as Viewed[]) {
        const it = items.find((i) => i.id === w.id);
        if (it) Object.assign(it, { lastViewedAt: Math.max(it.lastViewedAt ?? 0, w.at ?? 0) || null, views: it.views + w.views, resumeMs: it.resumeMs ?? w.resumeMs });
      }
      return;
    case 'leave_out_folders':
      for (const id of a.folders as number[]) {
        if (a.out) leftOut.add(id);
        else leftOut.delete(id);
      }
      return;
    case 'person_item_ids':
      return (a.people as number[]).map((p) => [p, query({ people: [p] }).map((i) => i.id)]);
    // The playable copy of a phone original: same folder, same name with .jpg / .mp4.
    case 'playable_copy': {
      const me = items.find((i) => i.id === a.id);
      if (!me) return null;
      const want = `${me.name.replace(/\.[^.]*$/, '')}.${me.kind === 'video' ? 'mp4' : 'jpg'}`.toLowerCase();
      return items.find((i) => i.id !== me.id && i.deletedAt == null && i.folderId === me.folderId && i.name.toLowerCase() === want)?.id ?? null;
    }
    case 'get_item':
      return items.find((i) => i.id === a.id);
    case 'all_tags': {
      const names = [...new Set(items.flatMap((i) => i.tags).concat(folders.flatMap((f) => f.tags)))];
      return names.map((n) => ({ name: n, items: items.filter((i) => i.tags.includes(n)).length, folders: folders.filter((f) => f.tags.includes(n)).length }));
    }
    case 'items_by_ids':
      return (a.ids as number[]).map((id) => items.find((i) => i.id === id)).filter((i) => i && i.deletedAt == null);
    case 'tags_of_items': {
      const list = items.filter((i) => (a.ids as number[]).includes(i.id));
      const own = [...new Set(list.flatMap((i) => i.tags))].sort((x, y) => x.localeCompare(y));
      const through = new Map<string, [string, string, number]>();
      for (const it of list) for (const c of chain(it.folderId)) for (const t of c.tags) {
        const k = `${t}|${c.id}`;
        through.set(k, [t, c.name, (through.get(k)?.[2] ?? 0) + 1]);
      }
      return { total: list.length, own: own.map((name) => ({ name, color: null, items: list.filter((i) => i.tags.includes(name)).length })), inherited: [...through.values()] };
    }
    case 'tag_items':
      return (a.tags as string[]).map((raw) => {
        const t = raw.trim().replace(/^#+/, '');
        const fresh = items.filter((i) => (a.ids as number[]).includes(i.id) && !i.tags.some((x) => x.toLowerCase() === t.toLowerCase()));
        for (const i of fresh) i.tags = [...i.tags, t];
        return [t, fresh.map((i) => i.id)];
      });
    case 'untag_items': {
      const had = items.filter((i) => (a.ids as number[]).includes(i.id) && i.tags.some((x) => x.toLowerCase() === String(a.tag).toLowerCase()));
      for (const i of had) i.tags = i.tags.filter((x) => x.toLowerCase() !== String(a.tag).toLowerCase());
      return had.map((i) => i.id);
    }
    case 'tag_folder':
    case 'untag_folder': {
      const f = folders.find((x) => x.id === a.folder);
      if (!f) return [];
      if (cmd === 'untag_folder') {
        f.tags = f.tags.filter((t) => t !== a.tag);
        return;
      }
      const fresh = (a.tags as string[]).map((t) => t.trim()).filter((t) => t && !f.tags.some((x) => x.toLowerCase() === t.toLowerCase()));
      f.tags = [...f.tags, ...fresh];
      return fresh;
    }
    case 'move_items':
      for (const it of items) if ((a.ids as number[]).includes(it.id)) it.folderId = a.folder as number | null;
      return (a.ids as number[]).length;
    case 'folder_samples':
      return query({ folder: a.folder as number, recursive: true }).slice(0, a.n as number).map((i) => i.id);
    case 'faces_review': {
      // Suggestions for Bahar: pictures from the holidays and the wedding.
      const pool = items.filter((i) => i.kind === 'image' && (i.folderId === 5 || i.folderId === 11)).slice(0, 18);
      return {
        people: [{
          person: { folder: 2, name: 'Bahar', known: 9, unsure: 0 },
          suggestions: pool.map((it, k) => ({ faceId: 1000 + it.id, item: it, frameMs: 0, x: 0.4, y: 0.35, w: 0.2, h: 0.25, confidence: 90 - k, sure: k % 3 !== 0 })),
        }],
        unknown: [],
        status: { queued: 0, scanned: items.length, faces: 40, failed: 0 },
      };
    }
    case 'river_faces': {
      // One face per person in each picture they are in; sizes vary so the "Smallest face" slider has something to do.
      const want = (a.people as number[]).length ? (a.people as number[]) : folders.filter((f) => f.person).map((f) => f.id);
      return items.filter((i) => i.deletedAt == null && i.kind !== 'video').flatMap((it) => want.filter((p) => isPerson(it, p)).map((p, k) => {
        const w = 0.08 + ((it.id * 13 + p * 7) % 17) / 100;
        const h = (w * (it.width ?? 1600)) / (it.height ?? 1200);
        return { id: it.id * 10 + p, media: it.id, person: p, x: 0.15 + k * 0.4 + ((it.id * 7) % 10) / 100, y: 0.12 + ((it.id * 3) % 20) / 100, w, h, frameMs: 0, px: Math.round(h * (it.height ?? 1200)), aspect: (it.width ?? 1600) / (it.height ?? 1200) };
      }));
    }
    case 'faces_of_many':
    case 'similar_needed':
      return [];
    // Exact copies: pictures of two folders pass for them, until they are stored once.
    case 'exact_groups': {
      const of = (f: number) => items.filter((i) => i.kind === 'image' && i.deletedAt == null && i.folderId === f && !i.copyOf);
      return a.folder != null ? [] : of(5).slice(0, 3).map((x, k) => [x, of(11)[k]]).filter((g) => g[1]);
    }
    case 'store_items_once': {
      const gs = a.groups as number[][];
      for (const g of gs) for (const id of g.slice(1)) Object.assign(items.find((i) => i.id === id)!, { copyOf: g[0] });
      for (const g of gs) items.find((i) => i.id === g[0])!.copyOf = g[0];
      return { items: gs.reduce((n, g) => n + g.length - 1, 0), bytes: 24e6, left: 0, stopped: false };
    }
    // Look-alikes and "Find similar": pictures next to each other in one folder pass for look-alikes.
    case 'similar_status': {
      const n = items.filter((i) => i.deletedAt == null && i.kind !== 'video').length;
      return { total: n, done: n };
    }
    case 'similar_groups': {
      const kinds = a.videos ? ['image', 'gif', 'video'] : ['image', 'gif'];
      const pool = query(a.folder == null ? {} : { folder: a.folder as number, recursive: true }).filter((i) => kinds.includes(i.kind));
      const byFolder = new Map<number | null, DItem[]>();
      for (const it of pool) byFolder.set(it.folderId, [...(byFolder.get(it.folderId) ?? []), it]);
      const out: DItem[][] = [];
      for (const list of byFolder.values()) for (let k = 0; k + 1 < list.length && out.length < 8; k += 5) out.push(list.slice(k, k + (a.level === 'loose' ? 3 : 2)));
      return out;
    }
    case 'similar_to': {
      const me = items.find((i) => i.id === a.id);
      if (!me) throw new Error('That item no longer exists.');
      return items.filter((i) => i.id !== me.id && i.deletedAt == null && i.folderId === me.folderId && i.kind !== 'video')
        .slice(0, 12).map((item, k) => ({ item, score: 0.95 - k * 0.03 }));
    }
    case 'set_folder_order': {
      const ids = a.ids as number[];
      const before = ids.map((id) => [id, folders.find((f) => f.id === id)?.order ?? 0]);
      ids.forEach((id, k) => { const f = folders.find((x) => x.id === id); if (f) f.order = k + 1; });
      return before;
    }
    case 'restore_folder_order':
      for (const [id, o] of a.before as [number, number][]) { const f = folders.find((x) => x.id === id); if (f) f.order = o; }
      return;
    case 'create_folder': {
      const parent = a.parent as number | null;
      const last = Math.max(0, ...kidsOf(parent).map((f) => f.order));
      const id = nextFolder++;
      folders.push({ id, name: String(a.name).trim(), parentId: parent, order: last + 1, createdAt: Math.floor(Date.now() / 1000), pinned: false, person: false, tags: [] });
      return id;
    }
    case 'move_folder': {
      const f = folders.find((x) => x.id === a.id);
      if (f) f.parentId = a.parent as number | null;
      return;
    }
    case 'set_pinned': {
      const f = folders.find((x) => x.id === a.id);
      if (f) f.pinned = !!a.on;
      return;
    }
    case 'set_cover': {
      const id = a.folder as number;
      if (chosenCovers.get(id) !== a.media) coverFrames.delete(id);
      if (a.media == null) chosenCovers.delete(id);
      else chosenCovers.set(id, a.media as number);
      return;
    }
    case 'set_cover_frame': {
      const id = a.folder as number;
      const pos = a.pos as FolderCard['coverPos'];
      if (pos) {
        chosenCovers.set(id, a.media as number);
        coverFrames.set(id, pos);
      } else coverFrames.delete(id);
      return;
    }
    case 'set_favourite':
      for (const it of items) if ((a.ids as number[]).includes(it.id)) it.favourite = !!a.on;
      return;
    case 'set_weight':
      for (const it of items) if ((a.ids as number[]).includes(it.id)) it.weight = a.weight as number;
      return;
    // Folders to the trash keeping favourites and free copies (the demo's folders themselves stay).
    case 'folders_protected': {
      const list = items.filter((i) => i.deletedAt == null && i.folderId != null && (a.ids as number[]).some((f) => below(f).includes(i.folderId!)));
      const fav = list.filter((i) => i.favourite).length;
      const copies = list.filter((i) => i.copyOf != null).length;
      return { favourites: fav, copies, originals: 0, total: list.filter((i) => i.favourite || i.copyOf != null).length };
    }
    case 'delete_folders_keeping': {
      const ids = a.ids as number[];
      const stamp = Date.now();
      const inside = items.filter((i) => i.deletedAt == null && i.folderId != null && ids.some((f) => below(f).includes(i.folderId!)));
      const hit = inside.filter((i) => !i.favourite && i.copyOf == null);
      for (const it of hit) it.deletedAt = stamp;
      return { stamp, items: hit.length, folders: 0, kept: inside.length - hit.length, gone: [] };
    }
    case 'restore_trashed':
      for (const it of items) if (it.deletedAt === a.stamp) it.deletedAt = null;
      return;
    // To the trash and back (Delete and Ctrl+Z).
    case 'delete_items':
    case 'restore_items': {
      const ids = a.ids as number[];
      const hit = items.filter((i) => ids.includes(i.id));
      for (const it of hit) it.deletedAt = cmd === 'delete_items' ? Date.now() : null;
      return cmd === 'delete_items' ? hit.length : { there: hit.length, homeless: 0 };
    }
    case 'folder_banner': {
      const b = banners.get(a.folder as number);
      const it = b && items.find((i) => i.id === b.media && i.deletedAt == null);
      return b && it ? { folder: a.folder, media: it.id, kind: it.kind, y: b.y, width: it.width, height: it.height } : null;
    }
    case 'set_banner':
      if (a.media == null) banners.delete(a.folder as number);
      else banners.set(a.folder as number, { media: a.media as number, y: Math.min(1, Math.max(0, (a.y as number | null) ?? 0.5)) });
      return;
    case 'set_note':
      if (!a.folder) {
        const it = items.find((i) => i.id === a.id);
        const old = it?.note ?? null;
        if (it) it.note = (a.note as string | null) || null;
        return old;
      }
      if (a.note) notes.set(a.id as number, String(a.note));
      else notes.delete(a.id as number);
      return a.note ?? null;
    case 'ui_get':
      return ui.get(a.key as string) ?? null;
    case 'ui_set':
      ui.set(a.key as string, a.value as string);
      return;
    case 'explain_match':
      return explain(a.id as number, a.filter as ItemFilter);
    case 'slot_machine_data':
      return slotData(a.folder as number | null);
    default:
      return NOT_DEMO;
  }
}
