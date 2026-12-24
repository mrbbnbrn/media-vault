// Working out depth maps, outlines, layers and borders before they're needed
// (pictures only, never GIFs or videos), so 3D photos and the subject effects
// start at once:
//
// - while idle: with a 3D or subject effect on and no keyboard or mouse for
//   IDLE_MS, the pictures being viewed are worked out (and saved), a block at
//   a time, one model after another (idlePlan), stopping as soon as there's
//   input, and waiting while something plays or moves on screen, background work is paused,
//   or you work in another program (the backend knows: userbusy.rs `may_prepare`);
// - while looking: the layers and the border of the next pictures
//   (layersAhead), once the one on screen has its own;
// - in the background, on request: the pictures missing a saved map (whole
//   vault, Settings → AI & 3D), every picture again (saved ones
//   cleared first), or the pictures of one folder or person folder (its
//   right-click menu). Every installed depth and outline model gets its own
//   maps (one model after another, so models aren't swapped back and forth),
//   or ("models in use") only the depth and outline models chosen in the 3D settings,
//   at the detail and edge settings in use. One job at a time, the rest wait their turn; progress
//   shows in Settings and in the background-jobs ring, with Stop. While something that moves is being
//   watched it waits (quietwork.ts). What was asked for is kept in the
//   vault until it is done or stopped (asked3d.ts), so it goes on after the next unlock.
//
// The maps go through the same one-at-a-time queues as the viewer (depth.ts,
// subject.ts), behind whatever the viewer needs right now. Layers and borders
// are made only as the viewer draws them with the settings in use now.

import { getSwitch, setSwitch } from './switches';
import { errText } from './text';
import { api, mediaUrl, onLocked, vaultSession, type DepthMap, type DerivedKind, type Item, type ItemFilter, type ViewerSettings } from './api';
import { viewerPrefs } from './prefs';
import { beginJob, endJob, updateJob } from './jobs';
import { driveFull, ensureSaved, notePictures, savedGone, savedId, saveFailures } from './derived';
import { depthAhead, depthChoice, depthOf, depthPack, depthSetup, depthTag, depthWanted, forgetDepth, knownDepth, lastSpeed, setupOf, softSetting, type DepthSetup } from './depth';
import { flatDepth, forgetSubjects, knownSubject, lastSubjectSpeed, maskStats, subjectAhead, subjectOf, subjectPack, subjectSetup, subjectSetupOf, subjectTag, subjectWanted, type SubjectSetup } from './subject';
import { backgroundPaused, giveWay, unseen, using, watching } from './bgpace';
import { WAITS, whenUnwatched } from './quietwork';
import { say } from './messages';
import { aboutTime } from './video3d';
import { onForget3d } from './forget3d';
import { foreFor, forgetLayers, layerKey, layersSettled, layerTags, mapKey, plateFor, refinedDepth } from './plate';
import { behindFor, behindsSettled, behindTag, borderFor, borderTag, bordersSettled, crispFor, forgetLooks } from './looklayers';
import { forgetScenes, hasScene } from './splat';
import { edgesStrength } from './layers';
import { inpaintChoice, inpaintPack } from './inpaint';
import { pictureSize } from './layerpixels';
import { knownMs, noteMs, stillSpeed } from './speeds3d';
import { askedPictures, forgetPictures, gotOn, picturesCleared, picturesOver } from './asked3d';

/** No keyboard or mouse for this long counts as idle (ms). */
export const IDLE_MS = 20000;

// ---- while idle ---------------------------------------------------------------------------------

/** Pictures worked through together, one model after another (two models that don't fit on the graphics card together are loaded twice per block, not per picture). */
export const IDLE_BLOCK = 20;
/** The layers and the border (the slow part) are made ahead for this many pictures. */
export const IDLE_LAYERS = 10;
/** One that keeps failing is left alone after this many tries. */
const IDLE_TRIES = 3;

export type IdleKind = 'depth' | 'outline' | 'layers' | 'border';
export interface IdleStep {
  kind: IdleKind;
  src: string;
}

/**
 * What to work out while idle, in order: the next pictures' depth, then their outlines, then the layers and
 * borders of the first few, then the next block's maps. `todo`: false for what's there already.
 */
export function idlePlan(srcs: string[], kinds: IdleKind[], todo: (kind: IdleKind, src: string) => boolean): IdleStep[] {
  const out: IdleStep[] = [];
  const add = (kind: IdleKind, list: string[]) => {
    if (kinds.includes(kind)) for (const src of list) if (todo(kind, src)) out.push({ kind, src });
  };
  for (let i = 0; i < srcs.length; i += IDLE_BLOCK) {
    const block = srcs.slice(i, i + IDLE_BLOCK);
    add('depth', block);
    add('outline', block);
    if (i === 0) {
      add('layers', block.slice(0, IDLE_LAYERS));
      add('border', block.slice(0, IDLE_LAYERS));
    }
  }
  return out;
}

/** Pictures already prepared this session (per kind and model), and how often one failed. */
const prepared = new Set<string>();
const tries = new Map<string, number>();
/** Pictures without a clear subject (per outline model): no layers to make. */
const noSubject = new Set<string>();
onForget3d(() => {
  prepared.clear();
  tries.clear();
  noSubject.clear();
});

/**
 * Prepares `list()` (picture addresses, in order) while the app is idle,
 * stopping as soon as there's input. `want`: which maps; the layers and border
 * the settings draw come with them. `playing`: something plays (it waits).
 * Returns the function that stops it.
 */
export function startIdlePrepare(list: () => string[], want: { depth: boolean; subject: boolean }, playing: () => boolean = () => false): () => void {
  let last = performance.now();
  let busy = false;
  let stopped = false;
  /** Nothing left to do, or not now: looked again after this (ms, performance.now()). */
  let nextLook = 0;
  /** Which items have which map saved, asked once. */
  const have = new Map<string, Promise<Set<number>>>();
  const offForget = onForget3d(() => have.clear());
  const poke = () => {
    last = performance.now();
    nextLook = 0;
  };
  const idle = () => !stopped && performance.now() - last >= IDLE_MS && !playing() && !watching() && !backgroundPaused() && !state.running;
  const events = ['keydown', 'pointermove', 'pointerdown', 'wheel', 'touchstart'] as const;
  for (const e of events) window.addEventListener(e, poke, { capture: true, passive: true });
  const timer = window.setInterval(() => {
    if (busy || performance.now() < nextLook || !idle()) return;
    busy = true;
    void (async () => {
      if (!(await cardFree())) nextLook = performance.now() + NOT_FREE_MS;
      else if (!(await idleRun(list(), want, async () => idle() && (await cardFree()) && idle(), idle, have))) nextLook = performance.now() + 60_000;
    })()
      .catch(() => {
        // (Something couldn't be saved, or asked: not again every second.)
        nextLook = performance.now() + 60_000;
      })
      .finally(() => {
        busy = false;
      });
  }, 1000);
  return () => {
    stopped = true;
    offForget();
    window.clearInterval(timer);
    for (const e of events) window.removeEventListener(e, poke, { capture: true });
  };
}

/** Somebody uses this computer, or another program needs the card: asked again after this (ms). */
const NOT_FREE_MS = 5000;
const cardFree = () => api.mayPrepareQuietly().catch(() => false);

/** One idle stretch: works through the plan until there's input (`goOn`: asked before each step). Returns whether something was still to do. */
async function idleRun(srcs: string[], want: { depth: boolean; subject: boolean }, goOn: () => Promise<boolean>, idle: () => boolean, have: Map<string, Promise<Set<number>>>): Promise<boolean> {
  if (want.depth && !depthSetup()) await depthPack();
  if (want.subject && !subjectSetup()) await subjectPack();
  const d = want.depth ? depthSetup() : null;
  const s = want.subject ? subjectSetup() : null;
  const layers = s ? await layerPlan() : null;
  const border = d ? await looksPlan() : null;
  const saved = (kind: DerivedKind, tag: string) => {
    const k = `${kind}|${tag}`;
    let p = have.get(k);
    if (!p) have.set(k, (p = api.derivedHave(kind, tag).then((ids) => new Set(ids)).catch(() => new Set<number>())));
    return p;
  };
  const tagOf: Record<IdleKind, string> = {
    depth: d ? depthTag(d) : '', outline: s ? subjectTag(s) : '', layers: layers ? `${layers.tags.fore}|${layers.tags.plate}` : '', border: border?.tag ?? '',
  };
  // Saved ones are only looked up, never read (reading them pushed the neighbours' maps out of memory).
  const sets: Record<IdleKind, Set<number>[]> = {
    depth: d ? [await saved('depth', depthTag(d))] : [],
    outline: s ? [await saved('outline', subjectTag(s))] : [],
    layers: layers ? [await saved('fore', layers.tags.fore), ...(layers.fillOk ? [await saved('plate', layers.tags.plate)] : [])] : [],
    border: border ? [await saved('plate', border.tag)] : [],
  };
  const keyOf = (x: IdleStep) => `${x.kind}|${tagOf[x.kind]}|${x.src}`;
  const near = new Set(srcs.slice(0, IDLE_LAYERS));
  const todo = (kind: IdleKind, src: string): boolean => {
    const key = keyOf({ kind, src });
    if (prepared.has(key) || (tries.get(key) ?? 0) >= IDLE_TRIES) return false;
    const id = savedId(src);
    // Not in a vault: only kept in memory, so only worth it for the next few (and no layers: those are big).
    if (id == null) {
      if (!near.has(src) || kind === 'layers' || kind === 'border') return false;
      return (kind === 'depth' ? knownDepth(src) : knownSubject(src)) === undefined;
    }
    if (kind === 'layers' && noSubject.has(`${subjectTag(s!)}|${src}`)) return false;
    return !sets[kind].every((x) => x.has(id));
  };
  const kinds: IdleKind[] = [...(d ? ['depth' as const] : []), ...(s ? ['outline' as const] : []), ...(layers ? ['layers' as const] : []), ...(border?.fillOk ? ['border' as const] : [])];
  const plan = idlePlan(srcs, kinds, todo);
  for (const step of plan) {
    if (!(await goOn())) return true;
    const x = { src: step.src, itemId: savedId(step.src) };
    const session = vaultSession();
    const before = saveFailures().n;
    let ok = false;
    if (step.kind === 'depth' || step.kind === 'outline') {
      const m = step.kind === 'depth' ? await depthOf(x.src) : await subjectOf(x.src);
      if (m && x.itemId != null) await ensureSaved(step.kind, tagOf[step.kind], x.itemId, m, session).catch(() => {}); // (counted: see below)
      ok = !!m;
    }
    else if (step.kind === 'layers') ok = (await makeLayers(x, layers!, true).catch(() => 'failed')) !== 'failed';
    else ok = await makeBorder(x, border!, true).catch(() => false);
    // (The drive is full, say: nothing is kept, so working out more would be for nothing.)
    const key = keyOf(step);
    if (saveFailures().n !== before) {
      if (idle()) tries.set(key, (tries.get(key) ?? 0) + 1);
      throw new Error(saveFailures().why);
    }
    if (ok) prepared.add(key);
    // (Input came, or the vault locked under it: that doesn't count as a failure.)
    else if (idle()) tries.set(key, (tries.get(key) ?? 0) + 1);
  }
  return plan.length > 0;
}

// ---- while looking: the next pictures' layers --------------------------------------------------------

/** Stayed on a picture this long (flicking through never starts it). */
const AHEAD_MS = 1200;
let aheadRun = 0;
/** One of them is at work (or about to begin). */
let aheadBusy = 0;
onForget3d(() => {
  aheadRun += 1;
});
const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));

/**
 * The layers and the border of the `next` pictures (as the viewer will draw them), once the one on screen
 * (`current`) has its own, so they don't start only when you get there. Each call replaces the last one.
 * `savedOnly`: something plays, or making them takes longer than a picture stays, so only those whose
 * layers are saved are fetched. `scenes`: Real 3D is on, so a picture with a saved scene needs none.
 */
export function layersAhead(current: string | null, next: string[], how: { savedOnly?: boolean; scenes?: boolean } = {}) {
  const mine = ++aheadRun;
  if (!next.length) return;
  const gone = () => mine !== aheadRun || backgroundPaused() || (!how.savedOnly && using().video);
  aheadBusy += 1;
  void (async () => {
    await sleep(AHEAD_MS);
    if (gone()) return;
    const layers = await layerPlan();
    let border = await looksPlan();
    let crisp = !!viewerPrefs().depthCrisp;
    if (how.savedOnly) {
      const ready = layers ? await savedLayers(layers) : null;
      if (gone()) return;
      next = next.filter((src) => ready?.has(savedId(src) ?? -1));
      current = null;
      border = null;
      crisp = false;
    }
    if ((!layers && !border && !crisp) || !next.length) return;
    if (current && !(how.scenes && (await hasScene(current)))) {
      // The one on screen goes first: its maps, then whatever the drawing asked for with them.
      if (layers) await subjectOf(current, false, undefined, true);
      if (layers?.depth || border || crisp) await depthOf(current, false, undefined, true);
      await sleep(200);
      await Promise.all([layersSettled(), bordersSettled(), behindsSettled()]);
    }
    for (const src of next) {
      const x = { src, itemId: savedId(src) };
      if (gone()) return;
      if (how.scenes && (await hasScene(src))) continue;
      if (layers) await makeLayers(x, layers, false).catch(() => 'failed');
      if (gone()) return;
      if (border) await makeBorder(x, border, false).catch(() => false);
      if (gone()) return;
      if (crisp) await makeBehindAhead(x).catch(() => {});
    }
  })().catch(() => {}).finally(() => {
    aheadBusy -= 1;
  });
}

/** The vault items that have everything these layers need saved (maps, layers and all). */
async function savedLayers(plan: LayerPlan): Promise<Set<number>> {
  const want: [DerivedKind, string][] = [['outline', subjectTag(plan.subject)], ['fore', plan.tags.fore], ['plate', plan.tags.plate], ...(plan.depth ? [['depth', depthTag(plan.depth)] as [DerivedKind, string]] : [])];
  const [first, ...rest] = (await Promise.all(want.map(([kind, tag]) => api.derivedHave(kind, tag).catch(() => [] as number[])))).map((ids) => new Set(ids));
  return new Set([...first].filter((id) => rest.every((s) => s.has(id))));
}

/** The viewer that asked is gone (or shows no 3D any more): nothing more is worked out ahead for it. */
export function stopAhead() {
  aheadRun += 1;
  depthAhead([]);
  subjectAhead([]);
}

/** Some 3D the viewer wants isn't done yet: maps of the picture on screen or the next ones, their layers. */
export const wants3d = () => depthWanted() || subjectWanted() || aheadBusy > 0;

/** How long the outline and the layers of one picture take here (ms), as far as that is known. */
export function layersMs(): { outline: number; all: number } {
  const s = subjectSetup();
  const p = viewerPrefs();
  const outline = (s && knownMs(stillSpeed.outline(s))) ?? 0;
  const use = layersInUse(p);
  return { outline, all: outline + ((use && knownMs(layersSpeed(use.fill))) ?? 0) + ((p.depthBorder && knownMs(borderSpeed(inpaintChoice(p)))) || 0) };
}

// ---- in the background, on request -------------------------------------------------------------

export interface RebuildState {
  running: boolean;
  done: number;
  total: number;
  /** What's being worked on ("the whole vault", "“Anna”"; null = nothing running). */
  what: string | null;
  /** Jobs waiting their turn. */
  waiting: number;
  /** What it's doing or how it ended, in a few words (null = nothing to say). */
  note: string | null;
  /** "1,240 maps, about 75 minutes", once it has been counted (null: not yet, or nothing to do). */
  plan?: string | null;
}

/** One request: which pictures, and whether saved ones are cleared and worked out again. */
export interface PrepareRequest {
  what: string;
  filters: ItemFilter[];
  /** Pictures picked one by one (besides what `filters` finds). */
  ids?: number[];
  /** Only pictures where the face scan found a face (not only poor ones); unscanned ones are left out. */
  onlyFaces?: boolean;
  /** Clear every saved map first and work everything out again. */
  again?: boolean;
  /** Only the depth and outline models chosen in the 3D settings (not every installed one). */
  inUse?: boolean;
  /** Outlines too, whatever uses them: there were some before they were all to be worked out again (kept with the request, for when it goes on later). */
  outlines?: boolean;
}

let state: RebuildState = { running: false, done: 0, total: 0, what: null, waiting: 0, note: null };
let stopAsked = false;
const queue: PrepareRequest[] = [];
/** Ended because nothing could be saved any more: still in the vault's list, so they go on after the next unlock. */
const heldBack: PrepareRequest[] = [];
const subs = new Set<() => void>();
const JOB = 'prepare-3d';

function set(p: Partial<RebuildState>) {
  state = { ...state, ...p };
  subs.forEach((f) => f());
}

export function rebuildState(): RebuildState {
  return state;
}

export function onRebuild(cb: () => void): () => void {
  subs.add(cb);
  return () => subs.delete(cb);
}

/** Stops the job running now (after the picture being worked on), drops the ones waiting, and doesn't go on with them later. */
export function stopRebuild() {
  forgetPictures();
  heldBack.length = 0;
  halt();
}

function halt() {
  queue.length = 0;
  if (state.running) {
    stopAsked = true;
    set({ waiting: 0, note: 'Stopping after this picture…' });
  }
}

/** The whole vault: only the pictures missing a saved map, or (again) everything after clearing. */
export function prepareVault(again: boolean, onlyFaces = false, inUse = false): 'started' | 'queued' | 'already' {
  return prepareInBackground({ what: 'the whole vault', filters: [{ kinds: ['image'] }], again, onlyFaces, inUse });
}

/** One folder (and its subfolders); a person folder also gets the pictures their face was recognised in. */
export function prepareFolder(f: { id: number; name: string; person: boolean }, onlyFaces = false, inUse = false): 'started' | 'queued' | 'already' {
  return prepareInBackground({ what: `“${f.name}”`, filters: folderFilters([f], true), onlyFaces, inUse });
}

/** Several folders (and their subfolders; person folders also get the pictures their face was recognised in). */
export function prepareFolders(fs: { id: number; name: string; person: boolean }[], what: string, onlyFaces = false, inUse = false): 'started' | 'queued' | 'already' {
  return prepareInBackground({ what, filters: folderFilters(fs, true), onlyFaces, inUse });
}

/** Pictures picked one by one (the selection). */
export function prepareItems(ids: number[], what: string, onlyFaces = false, inUse = false): 'started' | 'queued' | 'already' {
  return prepareInBackground({ what, filters: [], ids, onlyFaces, inUse });
}

/** The filters that find the pictures of these folders; `people`: a person folder also gets its recognised pictures elsewhere. */
export function folderFilters(fs: { id: number; person: boolean }[], people: boolean): ItemFilter[] {
  const out: ItemFilter[] = fs.map((f) => ({ folder: f.id, recursive: true, kinds: ['image'] }));
  const ps = fs.filter((f) => f.person).map((f) => f.id);
  if (people && ps.length) out.push({ people: ps, kinds: ['image'] });
  return out;
}

/** Adds a request (started at once when nothing runs). */
export function prepareInBackground(r: PrepareRequest): 'started' | 'queued' | 'already' {
  if (state.what === r.what && state.running && !stopAsked && !r.again && !!running?.onlyFaces === !!r.onlyFaces && !!running?.inUse === !!r.inUse) return 'already';
  if (queue.some((q) => q.what === r.what && !!q.again === !!r.again && !!q.onlyFaces === !!r.onlyFaces && !!q.inUse === !!r.inUse)) return 'already';
  // Asked for again after it ended early: this one takes its place.
  for (const h of heldBack.filter((q) => q.what === r.what && !!q.onlyFaces === !!r.onlyFaces && !!q.inUse === !!r.inUse)) {
    heldBack.splice(heldBack.indexOf(h), 1);
    picturesOver(h);
  }
  queue.push(r);
  askedPictures(r);
  if (state.running) {
    set({ waiting: queue.length });
    return 'queued';
  }
  void drain();
  return 'started';
}

async function drain() {
  while (queue.length) {
    const r = queue.shift()!;
    if (await runOne(r)) picturesOver(r);
    else heldBack.push(r);
  }
}

/** The still pictures these filters find, plus `ids` (ids must already be pictures). */
export async function pictureIds(filters: ItemFilter[], ids: number[] = []): Promise<number[]> {
  const seen = new Map<number, Item>();
  for (const f of filters) for (const i of await api.queryItems(f)) if (!seen.has(i.id)) seen.set(i.id, i);
  const out = [...seen.values()].filter((i) => i.kind === 'image' && i.deletedAt == null).map((i) => i.id);
  for (const id of ids) if (!seen.has(id)) out.push(id);
  return out;
}

async function picturesOf(filters: ItemFilter[], ids: number[] = []): Promise<{ kind: string; src: string; itemId: number }[]> {
  return (await pictureIds(filters, ids)).map((id) => ({ kind: 'image', src: mediaUrl(id), itemId: id }));
}

/** One model's work: its setup and the tag its maps are saved under. */
type Pass = { kind: 'depth'; setup: DepthSetup; tag: string; name: string } | { kind: 'outline'; setup: SubjectSetup; tag: string; name: string };

/** Every installed, usable depth and outline model, as the viewer would use it (detail and edges as set now). */
async function allPasses(): Promise<Pass[]> {
  const p = viewerPrefs();
  const detail = depthChoice(p).detail;
  const edges = softSetting(p);
  const [dms, sms] = await Promise.all([api.depthModels().catch(() => []), api.subjectModels().catch(() => [])]);
  // A half-precision model saves its maps under the full one's name: it does the work when both are there.
  const halfFirst = (a: { gpuOnly?: boolean }, b: { gpuOnly?: boolean }) => Number(!!b.gpuOnly) - Number(!!a.gpuOnly);
  dms.sort(halfFirst);
  sms.sort(halfFirst);
  const out: Pass[] = [];
  // (Not the ones made for videos: the viewer never uses them for pictures, and they are the slowest by far.)
  for (const m of dms.filter((x) => x.installed && !x.problem && !x.video)) {
    const setup = setupOf(await api.depthInfo(m.id, detail).catch(() => null), edges);
    if (setup && !out.some((o) => o.tag === depthTag(setup))) out.push({ kind: 'depth', setup, tag: depthTag(setup), name: m.name });
  }
  for (const m of sms.filter((x) => x.installed && !x.problem)) {
    const setup = subjectSetupOf(await api.subjectInfo(m.id).catch(() => null));
    if (setup && !out.some((o) => o.kind === 'outline' && o.tag === subjectTag(setup))) out.push({ kind: 'outline', setup, tag: subjectTag(setup), name: m.name });
  }
  return out;
}

/** About how long one picture takes one model here (ms), and whether that was measured. */
function passMs(p: Pass): { ms: number; measured: boolean } {
  const known = knownMs(p.kind === 'depth' ? stillSpeed.depth(p.setup) : stillSpeed.outline(p.setup));
  if (known != null) return { ms: known, measured: true };
  // The speed test doesn't count reading and decoding the picture.
  const test = p.kind === 'depth' ? lastSpeed(p.setup.model, p.setup.detail) : lastSubjectSpeed(p.setup.model);
  if (test) return { ms: test.ms + 100, measured: true };
  return { ms: p.kind === 'depth' ? (/large|base/.test(p.setup.model) ? 550 : 220) : /lite/.test(p.setup.model) ? 700 : 1600, measured: false };
}

/** The layers and the border of one picture, while that wasn't measured here (ms). */
const LAYERS_GUESS_MS = 1200;
const BORDER_GUESS_MS = 900;
const layersSpeed = (fill: string) => `still:layers:${fill || 'simple'}`;
const borderSpeed = (fill: string) => `still:border:${fill || 'simple'}`;

/** Outlines are worked out too when no effect that is on uses them (Settings, remembered on this computer; off unless ticked). */
const OUTLINES_TOO = 'mv-prep-outlines';
export function outlinesToo(): boolean {
  try {
    return getSwitch(OUTLINES_TOO) === '1';
  } catch {
    return false;
  }
}
export function setOutlinesToo(on: boolean) {
  try {
    setSwitch(OUTLINES_TOO, on ? '1' : '0');
  } catch { /* off then */ }
}

/** What the job running now has to do, once it has been counted: "1,240 maps, about 75 minutes"; or how it ended before that ("Nothing to do…"). */
export function whenPlanned(): Promise<string> {
  return new Promise((ok) => {
    const look = () => {
      if (state.running && !state.plan) return;
      subs.delete(look);
      ok(state.plan ?? state.note ?? '');
    };
    subs.add(look);
    look();
  });
}

export interface AllModelsPlan {
  models: string[];
  pictures: number;
  /** Maps not saved yet. */
  maps: number;
  seconds: number;
  /** Every model's time was measured on this computer (else partly a guess). */
  measured: boolean;
}

/** What "every installed model" would mean for this request: asked about before it starts. */
export async function allModelsPlan(r: PrepareRequest): Promise<AllModelsPlan> {
  const passes = await allPasses();
  let ids = await pictureIds(r.filters, r.ids);
  if (r.onlyFaces && ids.length) {
    const keep = new Set((await api.facesSplit(ids)).withFaces);
    ids = ids.filter((id) => keep.has(id));
  }
  const out: AllModelsPlan = { models: passes.map((p) => p.name), pictures: ids.length, maps: 0, seconds: 0, measured: true };
  for (const p of passes) {
    const have = r.again ? new Set<number>() : new Set(await api.derivedHave(p.kind, p.tag).catch(() => [] as number[]));
    const missing = ids.reduce((n, id) => n + (have.has(id) ? 0 : 1), 0);
    const t = passMs(p);
    out.maps += missing;
    out.seconds += (missing * t.ms) / 1000;
    if (missing) out.measured &&= t.measured;
  }
  return out;
}

/**
 * Only the depth and outline models chosen in the 3D settings (the ones the viewer uses). The outlines, by far
 * the slowest, only when an effect that is on uses them (or they are wanted anyway: outlinesToo), or when some
 * are saved and everything is to be worked out again.
 */
async function passesInUse(r: PrepareRequest): Promise<Pass[]> {
  if (!depthSetup()) await depthPack().catch(() => null);
  if (!subjectSetup()) await subjectPack().catch(() => null);
  const out: Pass[] = [];
  const d = depthSetup();
  const o = subjectSetup();
  if (d) out.push({ kind: 'depth', setup: d, tag: depthTag(d), name: 'depth' });
  if (o && r.again && !r.outlines && (await api.derivedHave('outline', subjectTag(o))).length) r.outlines = true;
  if (o && (outlineInUse(viewerPrefs()) || outlinesToo() || r.outlines)) out.push({ kind: 'outline', setup: o, tag: subjectTag(o), name: 'outline' });
  return out;
}

// ---- the 3D layers (Lift-off, Layered 3D, 3D only on the subject) -----------------------------------

type LayerPrefs = Pick<ViewerSettings, 'depthLift' | 'depthLayered' | 'depthSubjectOnly' | 'depthAuto' | 'depthMouse' | 'depthWiggle' | 'depthEdges3d' | 'depthCrisp' | 'depthEdgesStrength' | 'inpaintModel'>;

/**
 * The layers the viewer draws with these settings (Player.tsx, Depth3D.tsx): only this one set is made ahead.
 * Null: nothing that draws the subject as its own layer is on. `flat`: Lift-off on a still picture (no depth).
 */
export function layersInUse(p: LayerPrefs): { flat: boolean; edges: number; fill: string } | null {
  const lift = !!p.depthLift;
  if (!lift && !p.depthLayered && !p.depthSubjectOnly) return null;
  return {
    flat: lift && !p.depthAuto && !p.depthMouse && !p.depthWiggle,
    edges: p.depthEdges3d && !p.depthCrisp ? edgesStrength(p.depthEdgesStrength) : 0,
    // Lift-off and 3D only on the subject fill the background with Simple; only Layered 3D uses the chosen fill.
    fill: p.depthLayered ? inpaintChoice(p) : '',
  };
}

/** Something that uses the outline is on (as the viewer decides it). */
function outlineInUse(p: ViewerSettings): boolean {
  return !!p.depthLift || !!p.depthEdges3d || !!p.depthSubjectOnly || !!p.depthLayered || (!!p.depthFocus && (p.depthFocusOn ?? 'subject') === 'subject');
}

/** The layers in use now, with the models they are made with and the tags they are saved under (plate.ts layerTags). */
interface LayerPlan {
  subject: SubjectSetup;
  /** Null: on a flat picture. */
  depth: DepthSetup | null;
  edges: number;
  fill: string;
  /** Sharper fill. */
  sharp: boolean;
  /** The fill is there (else Simple stands in, and that isn't saved under the fill's name). */
  fillOk: boolean;
  tags: { fore: string; plate: string };
}

const fillThere = async (model: string) => !model || !!(await inpaintPack(model).catch(() => null))?.available;

async function layerPlan(): Promise<LayerPlan | null> {
  const use = layersInUse(viewerPrefs());
  if (!use) return null;
  if (!use.flat && !depthSetup()) await depthPack().catch(() => null);
  if (!subjectSetup()) await subjectPack().catch(() => null);
  const depth = use.flat ? null : depthSetup();
  const subject = subjectSetup();
  if (!subject) return null;
  const sharp = !!viewerPrefs().depthFillSharp;
  return { subject, depth, edges: use.edges, fill: use.fill, sharp, fillOk: await fillThere(use.fill), tags: layerTags(depth ? depthTag(depth) : 'flat', subjectTag(subject), use.edges, use.fill, sharp) };
}

/**
 * One picture's layers, made (or found saved) and saved. `wait`: the saving too (preparing in the background;
 * the plate is then skipped when it couldn't be saved anyway). 'none': no clear subject, so there are none.
 */
async function makeLayers(x: { src: string; itemId: number | null }, plan: LayerPlan, wait: boolean): Promise<'made' | 'none' | 'failed'> {
  const mask = await subjectOf(x.src, false, plan.subject, !wait);
  if (!mask) return 'failed';
  if (!maskStats(mask)) {
    noSubject.add(`${subjectTag(plan.subject)}|${x.src}`);
    return 'none';
  }
  let depth = plan.depth ? await depthOf(x.src, false, plan.depth, !wait) : flatDepth();
  if (!depth) return 'failed';
  const size = await pictureSize(x.src);
  if (!size) return 'failed';
  // Crisp edges: from the map the viewer draws with.
  if (plan.depth?.soft === 0) depth = (await crispFor(mapKey(x.src, depthTag(plan.depth), ''), x.src, size, depth)) ?? depth;
  // The same names the viewer uses, so what's made here is there when the picture comes.
  const name = plan.depth ? depthTag(plan.depth) : 'flat';
  const subject = subjectTag(plan.subject);
  const d = plan.edges > 0 ? refinedDepth(mapKey(x.src, name, subject), depth, mask, plan.edges) : depth;
  const layers = layerKey(x.src, name, subject, plan.edges);
  const save = (tag: string) => (x.itemId != null ? { id: x.itemId, tag, wait } : undefined);
  const fore = await foreFor(layers, { src: x.src, ...size, mask, depth: d, save: save(plan.tags.fore) });
  if (wait && !plan.fillOk) return fore ? 'made' : 'failed';
  const plate = await plateFor(layers, { src: x.src, ...size, mask, depth: d, model: plan.fill, sharp: plan.sharp, save: save(plan.tags.plate) });
  return fore && plate && !plate.failed ? 'made' : 'failed';
}

/** Border fill as the viewer would draw it now (null: off, or no depth model). */
interface LooksPlan {
  depth: DepthSetup;
  /** Sharper edges: the depth follows this model's outline first. */
  edges: number;
  subject: SubjectSetup | null;
  fill: string;
  fillOk: boolean;
  size: number;
  tag: string;
}

async function looksPlan(): Promise<LooksPlan | null> {
  const p = viewerPrefs();
  if (!p.depthBorder) return null;
  if (!depthSetup()) await depthPack().catch(() => null);
  const depth = depthSetup();
  if (!depth) return null;
  const outline = outlineInUse(p);
  if (outline && !subjectSetup()) await subjectPack().catch(() => null);
  const fill = inpaintChoice(p);
  const size = p.depthBorderSize ?? 0.08;
  return {
    depth, edges: p.depthEdges3d && !p.depthCrisp ? edgesStrength(p.depthEdgesStrength) : 0, subject: outline ? subjectSetup() : null,
    fill, fillOk: await fillThere(fill), size, tag: borderTag(depthTag(depth), size, fill),
  };
}

/** One picture's border, made (or found saved) and saved, as the viewer makes it. False: it didn't work out. */
async function makeBorder(x: { src: string; itemId: number | null }, plan: LooksPlan, wait: boolean): Promise<boolean> {
  let depth: DepthMap | null = await depthOf(x.src, false, plan.depth, !wait);
  if (!depth) return false;
  const name = depthTag(plan.depth);
  const subject = plan.subject ? subjectTag(plan.subject) : '';
  let edges = 0;
  if (plan.edges > 0 && plan.subject) {
    const mask = await subjectOf(x.src, false, plan.subject, !wait);
    if (mask && maskStats(mask)) {
      edges = plan.edges;
      depth = refinedDepth(mapKey(x.src, name, subject), depth, mask, edges);
    }
  }
  const natural = await pictureSize(x.src);
  if (!natural) return false;
  if (plan.depth.soft === 0) depth = (await crispFor(mapKey(x.src, name, ''), x.src, natural, depth)) ?? depth;
  const b = await borderFor(layerKey(x.src, name, subject, edges), {
    src: x.src, natural, size: plan.size, depth, model: plan.fill, save: x.itemId != null ? { id: x.itemId, tag: plan.tag, wait } : undefined,
  });
  return !!b && !b.failed;
}

/** Crisp edges: one picture's map and what lies behind its near things, as the viewer makes them (Depth3D.tsx). */
async function makeBehindAhead(x: { src: string; itemId: number | null }): Promise<void> {
  const s = depthSetup();
  if (!s || s.soft !== 0) return;
  const raw = await depthOf(x.src, false, s, true);
  const natural = await pictureSize(x.src);
  if (!raw || !natural) return;
  const p = viewerPrefs();
  const key = mapKey(x.src, depthTag(s), '');
  const depth = await crispFor(key, x.src, natural, raw);
  const model = inpaintChoice(p);
  if (depth) await behindFor(key, { src: x.src, natural, depth, model, sharp: !!p.depthFillSharp, save: x.itemId != null ? { id: x.itemId, tag: behindTag(depthTag(s), model, !!p.depthFillSharp) } : undefined });
}

/** The request being worked on. */
let running: PrepareRequest | null = null;

/** After this many saves in a row that failed (or at once when the drive is full) preparing ends: it would be for nothing. */
const UNSAVED_MAX = 3;

/** The saved 3D data of pictures was deleted: the copies in memory go too (else they'd be used without being saved again). */
export function forgetMade() {
  savedGone();
  forgetDepth();
  forgetSubjects();
  forgetLayers();
  forgetLooks();
  forgetScenes();
}

/** True: over and done with. False: it had to end early and should go on later (nothing could be saved any more). */
async function runOne(r: PrepareRequest): Promise<boolean> {
  const session = vaultSession();
  let keepIt = false;
  stopAsked = false;
  running = r;
  set({ running: true, plan: null, done: 0, total: 0, what: r.what, waiting: queue.length, note: 'Finding the pictures…' });
  beginJob({ id: JOB, label: 'Preparing 3D data', detail: `${r.what}${r.onlyFaces ? ', pictures with faces' : ''}${r.inUse ? ', models in use' : ''}`, long: true, unit: 'maps', cancel: stopRebuild, cancelLabel: 'Stop' });
  let ok = true;
  let failedMaps = 0;
  try {
    const passes = r.inUse ? await passesInUse(r) : await allPasses();
    if (!passes.length) {
      // (There may be an outline model that nothing uses now.)
      const unused = !!r.inUse && !!subjectSetup();
      set({ note: unused ? 'No depth model is installed, and no effect that needs outlines is on, so there is nothing to work out.' : 'No depth or outline model is installed, so there is nothing to work out.' });
      ok = false;
      return true;
    }
    let pics = await picturesOf(r.filters, r.ids);
    let skipped = 0;
    if (r.onlyFaces && pics.length) {
      const sp = await api.facesSplit(pics.map((p) => p.itemId));
      const keep = new Set(sp.withFaces);
      skipped = pics.length - keep.size;
      pics = pics.filter((p) => keep.has(p.itemId));
    }
    notePictures(pics);
    // The 3D layers for the settings in use now, and the border fill when it is on (after the maps they are made from).
    const plan = await layerPlan();
    const looks = await looksPlan();
    if (r.again && !stopAsked) {
      // Only what is made again below: other models' maps, and layers for other settings, stay.
      set({ note: 'Clearing the saved ones…' });
      const which: [DerivedKind, string][] = passes.map((p) => [p.kind, p.tag]);
      if (plan) which.push(['fore', plan.tags.fore], ...(plan.fillOk ? [['plate', plan.tags.plate] as [DerivedKind, string]] : []));
      if (looks?.fillOk) which.push(['plate', looks.tag]);
      await api.derivedRemove(pics.map((p) => p.itemId), which, session);
      picturesCleared(r);
      forgetMade();
    }
    // For each model, the pictures that don't have its map saved yet.
    const work = await Promise.all(passes.map(async (p) => {
      const have = new Set(await api.derivedHave(p.kind, p.tag).catch(() => [] as number[]));
      return { p, todo: pics.filter((x) => !have.has(x.itemId)) };
    }));
    let layerTodo: typeof pics = [];
    if (plan) {
      const tags: ['fore' | 'plate', string][] = [['fore', plan.tags.fore], ...(plan.fillOk ? [['plate', plan.tags.plate] as ['plate', string]] : [])];
      const sets = (await Promise.all(tags.map(([kind, tag]) => api.derivedHave(kind, tag).catch(() => [] as number[])))).map((h) => new Set(h));
      layerTodo = pics.filter((x) => !noSubject.has(`${subjectTag(plan.subject)}|${x.src}`) && sets.some((st) => !st.has(x.itemId)));
    }
    let borderTodo: typeof pics = [];
    if (looks?.fillOk) {
      const have = new Set(await api.derivedHave('plate', looks.tag).catch(() => [] as number[]));
      borderTodo = pics.filter((x) => !have.has(x.itemId));
    }
    const maps = work.reduce((n, w) => n + w.todo.length, 0);
    const total = maps + layerTodo.length + borderTodo.length;
    const already = pics.length * passes.length - maps;
    // How long that takes, from how long each really takes here (else a guess, put right by the time left in the ring).
    const ms = work.reduce((n, w) => n + w.todo.length * passMs(w.p).ms, 0)
      + layerTodo.length * (knownMs(layersSpeed(plan?.fill ?? '')) ?? LAYERS_GUESS_MS) + borderTodo.length * (knownMs(borderSpeed(looks?.fill ?? '')) ?? BORDER_GUESS_MS);
    const todoText = total ? `${total.toLocaleString()} ${total === 1 ? 'map' : 'maps'}, ${aboutTime(ms / 1000)}` : null;
    const noOutlines = r.inUse && subjectSetup() && !passes.some((p) => p.kind === 'outline') ? ' Outlines are left out: no effect that is on uses them.' : '';
    const left = skipped ? ` (${skipped.toLocaleString()} without faces, or not scanned for faces yet, left out)` : '';
    if (!stopAsked) set({ plan: todoText });
    set({ total, note: `${todoText ? `${todoText[0].toUpperCase()}${todoText.slice(1)}: ` : ''}${passes.length} ${passes.length === 1 ? 'model' : 'models'}, ${pics.length.toLocaleString()} ${pics.length === 1 ? 'picture' : 'pictures'}${r.onlyFaces ? ' with faces' : ''}${left}${already ? `, ${already.toLocaleString()} maps already saved` : ''}.${noOutlines}` });
    updateJob(JOB, { total });
    let done = 0;
    /** Ones that didn't work out (a picture that can't be read, the graphics card full). */
    let missed = 0;
    /** Nothing can be saved any more, and why. */
    let trouble = '';
    let unsaved = 0;
    const over = () => stopAsked || !!trouble;
    /** What the ring says it is at. */
    let at = r.what;
    const say3d = (detail: string) => updateJob(JOB, { detail: (at = detail) });
    /** Waiting because something plays: said in the ring and in Settings. */
    let noteWas: string | null = null;
    const waits = (on: boolean) => {
      updateJob(JOB, { detail: on ? `${at} · ${WAITS}` : at });
      const text = `Now ${WAITS}.`;
      if (on) {
        noteWas = state.note;
        set({ note: text });
      } else if (state.note === text) set({ note: noteWas });
    };
    /** One map, layer or border, made and saved (`make`: whether it worked out). False: this ends here. */
    const one = async (make: () => Promise<boolean>, speed = ''): Promise<boolean> => {
      // While you watch something that moves or use the window, preparing waits between pictures (bgpace.ts). Not
      // in a window nobody sees: its timers hardly run.
      do {
        await whenUnwatched(() => stopAsked, waits);
        if (!unseen()) await giveWay(() => stopAsked);
      } while (!stopAsked && !unseen() && watching());
      if (stopAsked) return false;
      const before = saveFailures().n;
      const t0 = performance.now();
      let ok = await make().catch(() => false);
      if (ok && speed) noteMs(speed, performance.now() - t0);
      const f = saveFailures();
      if (stopAsked && (!ok || f.n !== before)) return false;
      if (f.n !== before) {
        // Worked out, but not kept: that isn't done.
        ok = false;
        if (driveFull(f.why) || ++unsaved >= UNSAVED_MAX) {
          trouble = f.why;
          return false;
        }
      } else if (ok) unsaved = 0;
      if (!ok) missed += 1;
      done += 1;
      gotOn();
      set({ done });
      updateJob(JOB, { done });
      return true;
    };
    for (const { p, todo } of work) {
      if (over()) break;
      if (todo.length) say3d(`${r.what} · ${p.name}`);
      for (const x of todo) {
        const go = await one(async () => {
          const m = p.kind === 'depth' ? await depthOf(x.src, false, p.setup) : await subjectOf(x.src, false, p.setup);
          // (One from memory may never have been saved.)
          if (m && !stopAsked) await ensureSaved(p.kind, p.tag, x.itemId, m, session);
          return !!m;
        });
        if (!go) break;
      }
    }
    if (layerTodo.length && plan && !over()) {
      say3d(`${r.what} · Lift-off and Layered 3D layers`);
      for (const x of layerTodo) if (!(await one(async () => (await makeLayers(x, plan, true)) !== 'failed', layersSpeed(plan.fill)))) break;
    }
    if (borderTodo.length && looks && !over()) {
      say3d(`${r.what} · Border fill`);
      for (const x of borderTodo) if (!(await one(() => makeBorder(x, looks, true), borderSpeed(looks.fill)))) break;
    }
    if (trouble) {
      ok = false;
      keepIt = true;
      const full = driveFull(trouble);
      const saved = done - missed;
      const text = `Preparing 3D data (${r.what}) stopped: ${full ? "the vault's drive is full" : `nothing could be saved (${trouble.replace(/\.$/, '')})`}. ${saved.toLocaleString()} of ${total.toLocaleString()} maps are saved. ${full ? 'Free up some space there; the' : 'The'} rest goes on after the next unlock, or with “Work out the missing ones”.`;
      set({ note: text });
      say(text, 'problem');
    } else if (stopAsked) {
      ok = false;
      set({ note: `Stopped after ${done.toLocaleString()} of ${total.toLocaleString()} maps (${r.what}).` });
    } else if (!total) {
      set({ note: pics.length ? `Nothing to do: every picture in ${r.what} is already saved for every model.` : `No pictures in ${r.what}.` });
    } else {
      const made = done - missed;
      const bad = missed ? ` ${missed.toLocaleString()} didn't work out (a picture that can't be read, or the graphics card was full): “Work out the missing ones” tries them again.` : '';
      set({ note: `Done (${r.what}): ${made.toLocaleString()} ${made === 1 ? 'map' : 'maps'} worked out for ${passes.length} ${passes.length === 1 ? 'model' : 'models'}${already ? `, ${already.toLocaleString()} were already saved` : ''}.${bad}` });
      if (missed) ok = made > 0;
    }
    failedMaps = missed;
  } catch (e) {
    ok = false;
    set({ note: `Couldn't finish (${r.what}): ${errText(e)}` });
  } finally {
    endJob(JOB, { failed: !ok, summary: `${(state.done - failedMaps).toLocaleString()} maps prepared for 3D${failedMaps ? `, ${failedMaps.toLocaleString()} didn't work out` : ''}` });
    running = null;
    set({ running: false, plan: null, what: null, waiting: queue.length });
  }
  return !keepIt;
}

// Locking the vault stops it (nothing can be read or saved any more).
void onLocked(() => {
  halt();
  heldBack.length = 0;
  prepared.clear();
}).catch(() => {});
