// Saved depth maps and outlines (pictures only, never GIFs or videos): once
// a depth map or a subject outline has been worked out for a picture in the
// vault it is saved there (encrypted, like everything else), so it never has
// to be worked out again; before working one out, the saved one is tried.
// Each is saved for one model (and size), so maps from different models
// never mix. Settings → AI & 3D shows how many there are, and
// can clear them or work them all out again (prepare.ts).
//
// Which pictures can be saved: those the viewer was given as vault items
// (their address is mediaUrl(id)); depth.ts and subject.ts ask here.

import { api, mapBytes, mediaUrl, onLocked, parseDepth, vaultSession, type DepthMap, type DerivedKind } from './api';
import { forgetEpoch } from './forget3d';
import { errText } from './text';
import { parseTrackTag } from './trackformat';

const ids = new Map<string, number>();

/** These are the items being shown: the still pictures among them (vault items) can have saved maps. */
export function notePictures(items: { kind: string; src: string; itemId?: number | null }[]) {
  for (const it of items) if (it.kind === 'image' && it.itemId != null && plain(it.src) === mediaUrl(it.itemId)) ids.set(plain(it.src), it.itemId);
}

/** The address without "?r=…" (a picture whose rotation was saved is read again under a new one; it is the same item). */
const plain = (src: string) => src.split('?')[0];

/** The vault item a picture's address belongs to (null: not a still picture in the vault, so nothing is saved). */
export function savedId(src: string): number | null {
  return ids.get(plain(src)) ?? null;
}

void onLocked(() => ids.clear()).catch(() => {});

const subs = new Set<() => void>();
/** Something was saved (Settings refreshes its count). */
export function onSavedChange(cb: () => void): () => void {
  subs.add(cb);
  return () => subs.delete(cb);
}

/** Saved maps were added or removed somewhere else (Settings refreshes its count). */
export function savedChanged() {
  subs.forEach((f) => f());
}

/**
 * How a saved map's model reads: its name, then what it was made with
 * (depth: detail and edges; outline: size when not the usual).
 * `names`: model id → name, from the installed models.
 */
export function mapLabel(kind: DerivedKind, tag: string, names: Map<string, string>): { name: string; detail: string } {
  const d = /^(.+)@(\d+)~([\d.]+)$/.exec(tag);
  const o = /^(.+)@(\d+)$/.exec(tag);
  if (kind === 'depth' && d) {
    const [, model, side, soft] = d;
    const k = Number(soft);
    const edges = k === 0 ? 'crisp edges' : k === 1 ? 'edges as designed' : k < 1 ? `sharper edges (×${k})` : `softer edges (×${k})`;
    return { name: names.get(model) ?? model, detail: `${Number(side) <= 518 ? 'standard detail' : `high detail (${side} px)`} · ${edges}` };
  }
  if (kind === 'outline' && o) {
    const [, model, side] = o;
    return { name: names.get(model) ?? model, detail: Number(side) === 1024 ? '' : `${side} px` };
  }
  const fillNames: Record<string, string> = { simple: 'Simple fill', lama: 'LaMa fill', migan: 'MI-GAN fill', 'lama-s': 'LaMa fill, sharper', 'migan-s': 'MI-GAN fill, sharper' };
  // Crisp edges: depth tag _ h1 _ fill (looklayers.ts behindTag).
  const c = /^(.+?)@\d+~[\d.]+_h\d+_([a-z0-9-]+)$/.exec(tag);
  if (kind === 'plate' && c) return { name: names.get(c[1]) ?? c[1], detail: `behind crisp edges · ${fillNames[c[2]] ?? c[2]}` };
  const fillName = (f: string) => fillNames[f] ?? (names.has(f) ? `${names.get(f)} fill` : f);
  if (kind === 'plate' && tag === 'sharp@1536') return { name: 'SHARP', detail: 'real 3D scene' };
  // Border fill: depth tag _ b<size %> _ fill (looklayers.ts borderTag).
  const b = /^(.+?)@\d+~[\d.]+_b(\d+)_([a-z0-9-]+)$/.exec(tag);
  if (kind === 'plate' && b) {
    const [, depth, size, fill] = b;
    return { name: names.get(depth) ?? depth, detail: `border fill ${size} % · ${fillName(fill)}` };
  }
  // 3D layers: depth tag _ outline tag _ e<edges> [_ fill] (plate.ts layerTags).
  const l =/^(.+?)@(\d+)~[\d.]+_(.+?)@\d+_e([\d.]+)(?:_(.+))?$/.exec(tag);
  if ((kind === 'plate' || kind === 'fore') && l) {
    const [, depth, , outline, edges, fill] = l;
    const fills = fillNames;
    const parts = [`outline ${names.get(outline) ?? outline}`, Number(edges) > 0 ? 'sharper edges' : '', fill ? fills[fill] ?? (names.has(fill) ? `${names.get(fill)} fill` : fill) : ''].filter(Boolean);
    return { name: names.get(depth) ?? depth, detail: parts.join(' · ') };
  }
  // Videos' and GIFs' prepared 3D (trackformat.ts trackTag).
  const t = kind === 'track' ? parseTrackTag(tag) : null;
  if (t) {
    const fills: Record<string, string> = { simple: 'Simple fill', lama: 'LaMa fill', migan: 'MI-GAN fill' };
    const sub = /^(.+)@\d+$/.exec(t.subject)?.[1] ?? t.subject;
    const parts = [
      t.subject ? `outline ${names.get(sub) ?? sub}` : 'depth only',
      t.edges > 0 ? 'sharper edges' : '',
      t.plate ? `${fills[t.fill || 'simple'] ?? t.fill}${t.fillEvery > 1 ? ` on every ${t.fillEvery === 2 ? '2nd' : '3rd'} frame` : ''}` : t.subject ? 'no Layered 3D' : '',
      `${t.size} px`,
      t.every === 2 ? 'every 2nd frame' : '',
    ].filter(Boolean);
    const dm = /^(.+)@/.exec(t.depth)?.[1] ?? t.depth;
    return { name: names.get(dm) ?? dm, detail: parts.join(' · ') };
  }
  return { name: tag, detail: '' };
}

/**
 * A save of the removed look More layers (2026-11-27): depth tag _ outline tag
 * (or nomask) _ e<edges> _ m<max><cut> _ fill _ l<n><key>[r2|r3] _ <layer>.
 * Not listed in Delete 3D data; the backend deletes them once after unlock
 * (derived.rs `is_more_layers_tag`, the same shape).
 */
export function isMoreLayersTag(kind: string, tag: string): boolean {
  return kind === 'plate' && /^.+?@\d+~[\d.]+_.+?_e[\d.]+_m\d[smb]_[a-z0-9-]+_l\d[0-9a-z]*_\d$/.test(tag);
}

/** The saved map of this picture for this model (null when none is saved, or it can't be read). */
export async function loadSaved(kind: DerivedKind, model: string, id: number): Promise<DepthMap | null> {
  try {
    const b = await api.derivedGet(id, kind, model);
    const m = b ? parseDepth(b) : null;
    if (m) kept.set(m, { key: `${kind}|${model}|${id}`, done: Promise.resolve() });
    return m;
  } catch {
    return null;
  }
}

/** The maps in memory that are in the vault too, or on their way there. */
let kept = new WeakMap<DepthMap, { key: string; done: Promise<void> }>();
/** The saved ones were deleted: a copy still in memory counts as not saved. */
export function savedGone() {
  kept = new WeakMap();
}

/** How many saves of 3D data failed so far (maps, layers, borders), and why the last one did. */
let failures = { n: 0, why: '' };
export const saveFailures = (): Readonly<typeof failures> => failures;
export function noteSaveFailed(e: unknown) {
  failures = { n: failures.n + 1, why: errText(e) };
}
/** That was a full drive (as diskspace.rs tells it): nothing more can be saved until there is room. */
export const driveFull = (why: string) => /os error (112|39|28)\b|not enough space on the disk|no space left|storage full|disk full/i.test(why);

/**
 * Saves a map just worked out (in the background; a failure only means it's worked out again next time).
 * `session`: vaultSession() when working it out began, so it can't end up in another vault.
 */
export function putSaved(kind: DerivedKind, model: string, id: number, m: DepthMap, session: number): Promise<void> {
  const done = api.derivedPut(id, kind, model, mapBytes(m), session).then(() => subs.forEach((f) => f()));
  const mine = kept;
  mine.set(m, { key: `${kind}|${model}|${id}`, done });
  done.catch((e) => {
    mine.delete(m);
    noteSaveFailed(e);
    console.warn(`Couldn't save the ${kind} map:`, e);
  });
  return done;
}

/** Returns once this map is really in the vault (saved now when it only is in memory, for example because saving failed before); throws when it can't be. */
export async function ensureSaved(kind: DerivedKind, model: string, id: number, m: DepthMap, session: number): Promise<void> {
  const k = kept.get(m);
  await (k?.key === `${kind}|${model}|${id}` ? k.done : putSaved(kind, model, id, m, session));
}

/**
 * Works out a map with `compute`, trying the saved one first and saving a new
 * one (for still pictures in the vault; anything else is just worked out).
 */
export async function savedOr(kind: DerivedKind, model: string, src: string, compute: () => Promise<DepthMap | null>): Promise<DepthMap | null> {
  const id = savedId(src);
  if (id == null) return compute();
  const session = vaultSession();
  const got = await loadSaved(kind, model, id);
  if (got) return got;
  const epoch = forgetEpoch();
  const m = await compute();
  // Not when the picture's file was replaced meanwhile (a saved rotation): this map is the old picture's.
  if (m && epoch === forgetEpoch()) void putSaved(kind, model, id, m, session).catch(() => {});
  return m;
}
