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

import { api, mapBytes, mediaUrl, onLocked, parseDepth, type DepthMap, type DerivedKind } from './api';
import { forgetEpoch } from './forget3d';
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
    const edges = k === 1 ? 'edges as designed' : k < 1 ? `sharper edges (×${k})` : `softer edges (×${k})`;
    return { name: names.get(model) ?? model, detail: `${Number(side) <= 518 ? 'standard detail' : `high detail (${side} px)`} · ${edges}` };
  }
  if (kind === 'outline' && o) {
    const [, model, side] = o;
    return { name: names.get(model) ?? model, detail: Number(side) === 1024 ? '' : `${side} px` };
  }
  const fillNames: Record<string, string> = { simple: 'Simple fill', lama: 'LaMa fill', migan: 'MI-GAN fill' };
  const fillName = (f: string) => fillNames[f] ?? (names.has(f) ? `${names.get(f)} fill` : f);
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
    const fills: Record<string, string> = { simple: 'Simple fill', lama: 'LaMa fill', migan: 'MI-GAN fill' };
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
    return b ? parseDepth(b) : null;
  } catch {
    return null;
  }
}

/** Saves a map just worked out (in the background; a failure only means it's worked out again next time). */
export function putSaved(kind: DerivedKind, model: string, id: number, m: DepthMap) {
  void api.derivedPut(id, kind, model, mapBytes(m)).then(() => subs.forEach((f) => f())).catch((e) => console.warn(`Couldn't save the ${kind} map:`, e));
}

/**
 * Works out a map with `compute`, trying the saved one first and saving a new
 * one (for still pictures in the vault; anything else is just worked out).
 */
export async function savedOr(kind: DerivedKind, model: string, src: string, compute: () => Promise<DepthMap | null>): Promise<DepthMap | null> {
  const id = savedId(src);
  if (id == null) return compute();
  const got = await loadSaved(kind, model, id);
  if (got) return got;
  const epoch = forgetEpoch();
  const m = await compute();
  // Not when the picture's file was replaced meanwhile (a saved rotation): this map is the old picture's.
  if (m && epoch === forgetEpoch()) putSaved(kind, model, id, m);
  return m;
}
