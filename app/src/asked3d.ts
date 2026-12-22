// What 3D preparing was asked for and isn't done yet, kept in the vault (its
// encrypted settings, never the browser's storage): so it goes on after the app
// was closed, the vault locked or the PC restarted (resume3d.ts). Videos and GIFs
// one by one with the choices ticked for them; for pictures the request itself
// (what is missing is looked up again each time). A job takes its entry out when
// it is done or failed; Stop takes all of them out; a lock leaves them there.

import { dropSwitch, getSwitch, setSwitch } from './switches';
import { api, onLocked } from './api';
import type { PrepareRequest } from './prepare';
import { cleanChoices, type Video3dChoices } from './trackformat';

const KEY = 'prepare3d';
/** Written at most this often (ms). */
const EVERY_MS = 600;

export interface Asked3d {
  videos: Map<number, Video3dChoices>;
  pictures: PrepareRequest[];
}

/** A random name for this vault's list, kept with it: the starts counted on this computer belong to it. */
let run = '';
/** What was read from this vault and nobody has started again yet. */
let waiting: Asked3d | null = null;
/** What the jobs of this session still have to do. */
const videos = new Map<number, Video3dChoices>();
const pictures = new Map<PrepareRequest, PrepareRequest>();
/** Reading it from the vault (once per unlock, and before anything is written). */
let reading: Promise<void> | null = null;
let timer: ReturnType<typeof setTimeout> | null = null;

function parse(raw: string | null): Asked3d | null {
  try {
    const j = JSON.parse(raw ?? 'null') as { run?: string; videos?: { c: Partial<Video3dChoices>; ids: number[] }[]; pictures?: PrepareRequest[] } | null;
    if (!j) return null;
    if (typeof j.run === 'string') run = j.run;
    const v = new Map<number, Video3dChoices>();
    for (const g of j.videos ?? []) {
      const c = cleanChoices(g.c);
      for (const id of g.ids) if (Number.isInteger(id)) v.set(id, c);
    }
    const p = (j.pictures ?? []).filter((r) => typeof r?.what === 'string' && Array.isArray(r.filters));
    return v.size || p.length ? { videos: v, pictures: p } : null;
  } catch {
    return null;
  }
}

const runName = () => (run ||= Math.random().toString(36).slice(2, 10));

/** As it is kept: videos with the same choices together. */
function text(): string {
  const all = new Map([...(waiting?.videos ?? []), ...videos]);
  const groups = new Map<string, number[]>();
  for (const [id, c] of all) {
    const k = JSON.stringify(c);
    const g = groups.get(k);
    if (g) g.push(id);
    else groups.set(k, [id]);
  }
  const p = [...(waiting?.pictures ?? []), ...pictures.values()];
  if (!all.size && !p.length) return '';
  return JSON.stringify({ run: runName(), videos: [...groups].map(([c, ids]) => ({ c: JSON.parse(c) as Video3dChoices, ids })), pictures: p });
}

function read(): Promise<void> {
  if (reading) return reading;
  const mine: Promise<void> = api.uiGet(KEY).then((raw) => {
    waiting = parse(raw);
  }).catch((e) => {
    // (Nothing is written over a list that couldn't be read.)
    if (reading === mine) reading = null;
    throw e;
  });
  return (reading = mine);
}

function write() {
  timer ??= setTimeout(() => {
    timer = null;
    const mine = read();
    void mine.then(() => {
      // (Locked meanwhile: another vault may be open by now.)
      if (reading === mine) return api.uiSet(KEY, text());
    }).catch(() => {});
  }, EVERY_MS);
}

/**
 * What runs was started by the app itself after an unlock, and nothing was asked for since: it doesn't
 * hold back the auto-lock, and locking or closing doesn't ask about it (keepopen.ts). Nothing is lost
 * by it: it goes on the next time again.
 */
let ownStart = false;
let onItsOwn = false;
export const runsOnItsOwn = () => onItsOwn;
/** You said so after all: it holds back the auto-lock and keeps the computer awake like any job you start. */
export function untilDone() {
  onItsOwn = false;
}
export function startOnItsOwn(start: () => void) {
  ownStart = true;
  try {
    start();
  } finally {
    ownStart = false;
  }
}

// ---- the jobs (video3d.ts, prepare.ts) ------------------------------------------------------

export function askedVideo(id: number, c: Video3dChoices) {
  onItsOwn = ownStart;
  waiting?.videos.delete(id);
  videos.set(id, c);
  write();
}
/** It is done, or it failed, or it was stopped on its own. */
export function videoOver(id: number) {
  if (videos.delete(id)) write();
}
export function askedPictures(r: PrepareRequest) {
  onItsOwn = ownStart;
  pictures.set(r, r);
  write();
}
/** Its saved maps were cleared: going on later must not clear what was made since. */
export function picturesCleared(r: PrepareRequest) {
  if (!pictures.has(r)) return;
  pictures.set(r, { ...r, again: false });
  write();
}
export function picturesOver(r: PrepareRequest) {
  if (pictures.delete(r)) write();
}
/** Stop was pressed: nothing of it starts again by itself, what was left from before neither. */
export function forgetVideos() {
  if (!videos.size && !waiting?.videos.size) return;
  videos.clear();
  waiting?.videos.clear();
  write();
}
export function forgetPictures() {
  if (!pictures.size && !waiting?.pictures.length) return;
  pictures.clear();
  waiting?.pictures.splice(0);
  write();
}

// How often the app stopped (a crash, a hard close) after it had started this again by itself, without anything
// getting done since: counted when it starts, and taken back when the vault locks or closes as it should. On this
// computer, not in the vault: it has to be there after a crash, and the vault isn't saved just for it.
const STARTS = 'mv-3d-starts';
/** This session's start is in the count. */
let counted = false;
export function startsSoFar(): number {
  try {
    const [of, n] = (getSwitch(STARTS) ?? '').split(' ');
    return run && of === run ? Number(n) || 0 : 0;
  } catch {
    return 0;
  }
}
function setStarts(n: number) {
  try {
    if (n) setSwitch(STARTS, `${runName()} ${n}`, true);
    else if (startsSoFar()) dropSwitch(STARTS); // (not another vault's)
  } catch { /* not counted then */ }
}
/** Something got done: preparing isn't what makes the app stop each time. */
export function gotOn() {
  if (counted || startsSoFar()) setStarts(0);
  counted = false;
}

// ---- after an unlock (resume3d.ts) ------------------------------------------------------------

/** What is left from before (null: nothing). Gets smaller when something of it is asked for again or stopped. */
export async function leftFromBefore(): Promise<Asked3d | null> {
  await read();
  return waiting;
}
/** It is started again now (the jobs note it themselves), or it isn't wanted any more. */
export function takeLeft(how: 'start' | 'forget') {
  setStarts(how === 'start' ? startsSoFar() + 1 : 0);
  counted = how === 'start';
  waiting = null;
  write();
}

// The vault locked: what is in it stays there, and nothing of it is taken along into another one.
void onLocked(() => {
  if (timer) clearTimeout(timer);
  timer = null;
  // (It got through this time, even when nothing was finished: you were using the window, or it is paused.)
  if (counted) setStarts(startsSoFar() - 1);
  counted = false;
  run = '';
  reading = null;
  waiting = null;
  onItsOwn = false;
  videos.clear();
  pictures.clear();
}).catch(() => {});
