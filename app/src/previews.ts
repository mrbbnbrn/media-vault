// Previews of videos and GIFs in the grid.
//
// Every video gets two small things, made once in the background and kept
// encrypted with the thumbnails:
//  - a frame strip: 48 little frames in one picture (WebP; older ones JPEG) (flip-books and
//    seek-bar previews), and
//  - a preview clip ("tiny" in the code): a few seconds of silent video, at most
//    960 pixels wide, made of short pieces spread through the video.
// A GIF gets a clip of its whole loop (at most 15 s): a video costs far less to
// play than a GIF. Light GIFs play as they are (previewplan.ts lightGif).
// The video tool makes them in one go (a few seconds); without it, or for a
// file it can't read, the window does (tinyclip.ts).
// Clips made before December 2026 are 426 pixels wide: they are used until the
// new one is made, which comes last (cmd_media.rs next_previews).
// Which tile shows what: previewplan.ts gridLayers.

import { useSyncExternalStore } from 'react';
import { api, jobsApi, mediaUrl, type PreviewPlan, type PreviewTask } from './api';
import { loopJob } from './jobs';
import { makeGifClip, makeVideoPreviews } from './tinyclip';
import { previewsPaused, onPreviewsPaused, whenPreviewsMayRun } from './previewgate';
import { giveWay, watching } from './bgpace';
import { onVaultClosed } from './vaultclosed';
import { passing, Retries } from './retries';
import { errText } from './text';

export const COLS = 8;
export const ROWS = 6;
export const FRAMES = COLS * ROWS;
/** Frames per second of a flip-book. */
export const CLIP_FPS = 8;

// ---- what is taken from where ----------------------------------------------------------------

/** When (seconds) each strip frame is taken: a few short moments spread through the video. */
export function frameTimes(duration: number): number[] {
  if (!Number.isFinite(duration) || duration <= 0) return Array.from({ length: FRAMES }, () => 0);
  const per = FRAMES / 4;
  const step = 1 / CLIP_FPS;
  if (duration >= 4 * per * step * 1.6) {
    const starts = PIECE_AT.map((p) => p * duration);
    return starts.flatMap((s) => Array.from({ length: per }, (_, i) => Math.min(duration - 0.05, s + i * step)));
  }
  // Short videos: frames spread over the whole video.
  return Array.from({ length: FRAMES }, (_, i) => Math.min(duration - 0.05, (i * duration) / FRAMES));
}

/** Where the pieces start, as parts of the video's length (the same moments as the strip). */
const PIECE_AT = [0.1, 0.33, 0.56, 0.79];
/** Length of one piece of a tiny clip (s): the strip's 12 frames at 8 a second. */
export const TINY_PIECE = (FRAMES / 4) / CLIP_FPS;
/** Longest tiny clip of a short video (s). */
export const TINY_MAX = 6;

/** The pieces a tiny clip is made of: four 1.5 s pieces of a long video, or its start. */
export function tinyPieces(duration: number): { starts: number[]; piece: number } {
  if (!Number.isFinite(duration) || duration <= 0) return { starts: [0], piece: 1 };
  if (duration >= 4 * TINY_PIECE * 1.6) return { starts: PIECE_AT.map((p) => Math.round(p * duration * 1000) / 1000), piece: TINY_PIECE };
  return { starts: [0], piece: Math.max(0.2, Math.min(TINY_MAX, duration - 0.05)) };
}

/** What the video tool is asked to make: the same moments as `frameTimes` and `tinyPieces`. */
export function previewPlan(duration: number, strip: boolean, tiny: boolean): PreviewPlan {
  const p = tinyPieces(duration);
  const long = p.starts.length > 1;
  return { ...p, step: long ? 1 / CLIP_FPS : duration / FRAMES, per: FRAMES / p.starts.length, strip, tiny };
}

/** Where in the real video a moment of the tiny clip comes from (to carry on from there). */
export function tinyToSource(tinyTime: number, duration: number): number {
  const { starts, piece } = tinyPieces(duration);
  const total = starts.length * piece;
  const t = ((tinyTime % total) + total) % total;
  const k = Math.min(starts.length - 1, Math.floor(t / piece));
  return Math.min(Math.max(0, duration - 0.1), starts[k] + (t - k * piece));
}

/** Long side of a preview clip (videotool.rs TINY_LONG_SIDE). */
export const CLIP_LONG_SIDE = 960;

/** Size of a preview clip: 960 on the long side, even numbers, never bigger than the video. */
export function tinySize(w: number, h: number): { w: number; h: number } {
  const long = Math.min(CLIP_LONG_SIDE, Math.max(w, h));
  const s = long / Math.max(w, h, 1);
  const even = (x: number) => Math.max(2, Math.floor((x * s) / 2 + 0.01) * 2);
  return { w: even(w), h: even(h) };
}

// ---- background maker -----------------------------------------------------------------------

let running = false;
let stopFn: (() => void) | null = null;
let wake: (() => void) | null = null;
let prefer: number[] = [];
export type PreviewKind = 'strip' | 'tiny';
const madeListeners = new Set<(id: number, kind: PreviewKind) => void>();

let missing: number[] = [];
/** A tile without a clip came on screen while the maker was busy: no rest after this one. */
let hurry = false;

/**
 * The videos and GIFs on screen, nearest the middle first: what they still need is made before anything
 * else. `without`: those of them that have no clip at all yet; new ones don't wait for the maker's rest.
 */
export function preferPreviews(ids: number[], without: number[]) {
  const fresh = without.some((id) => !missing.includes(id));
  prefer = ids.slice(0, 64);
  missing = without;
  if (!fresh) return;
  hurry = true;
  wake?.();
}

/** Folder covers that play without a clip: theirs come right after those of the tiles on screen. */
const covers = new Map<number, number>();
export function wantCoverClip(id: number): () => void {
  covers.set(id, (covers.get(id) ?? 0) + 1);
  return () => {
    const n = (covers.get(id) ?? 1) - 1;
    if (n > 0) covers.set(id, n);
    else covers.delete(id);
  };
}

/** The maker's rest (ms) after a clip that took `took` ms: a real one while something moving is watched, short for a tile on screen without a clip. */
export function restAfter(took: number, watched: boolean, onScreen: boolean): number {
  if (!watched) return 150;
  return onScreen ? 400 : Math.max(2000, Math.min(15_000, took * 1.5));
}

export function onPreviewMade(cb: (id: number, kind: PreviewKind) => void): () => void {
  madeListeners.add(cb);
  return () => madeListeners.delete(cb);
}

/** Make the frame strip of one video, in memory (WebP bytes, or JPEG where WebP can't be made). */
export async function makePreviewStrip(id: number): Promise<Uint8Array> {
  const m = await makeVideoPreviews(mediaUrl(id), { strip: true, tiny: false });
  return m.strip!;
}

/** The last few makes, for the measurements (Settings → About → self-test, dev tools). */
export const makerLog: { id: number; ms: number; how: string }[] = [];

let noTool = false;
const retries = new Retries();

/** Make what one video or GIF is missing. */
async function makeFor(t: PreviewTask, stopped: () => boolean) {
  const t0 = performance.now();
  let { needStrip, needTiny } = t;
  let how = '';
  let toolSays = '';
  const gif = t.kind === 'gif';
  // The video tool makes them outside the window (and the clip in H.264) when it is installed.
  if (!noTool && (t.durationMs || gif)) {
    try {
      // (For a GIF the plan says nothing: it is always the whole loop.)
      const made = await api.makePreviewsWithTool(t.id, previewPlan(gif ? 1 : t.durationMs! / 1000, needStrip, needTiny));
      if (made?.still) {
        retries.forget(t.id);
        return 'tool: does not move';
      }
      if (made) {
        how = 'tool';
        if (made.strip) madeListeners.forEach((l) => l(t.id, 'strip'));
        if (made.tiny) madeListeners.forEach((l) => l(t.id, 'tiny'));
        needStrip &&= !made.strip;
        needTiny &&= !made.tiny;
      } else noTool = true;
    } catch (e) {
      // The window tries instead.
      toolSays = `; video tool: ${errText(e)}`;
    }
  }
  if (!needStrip && !needTiny) {
    retries.forget(t.id);
    return `${how} ${Math.round(performance.now() - t0)} ms`;
  }
  if (stopped()) return how;
  let made: { strip?: Uint8Array; tiny?: Uint8Array | null };
  try {
    made = gif ? await makeGifClip(mediaUrl(t.id)) : await makeVideoPreviews(mediaUrl(t.id), { strip: needStrip, tiny: needTiny });
  } catch (e) {
    if (stopped()) return how;
    // A wait that was too long, not a video that can't be read: again later.
    if (passing(e) && retries.again(t.id)) return how + ' later';
    retries.forget(t.id);
    if (needStrip) await api.previewFailed(t.id, errText(e) + toolSays).catch(() => {});
    if (needTiny) await api.tinyFailed(t.id).catch(() => {});
    return how + ' failed';
  }
  retries.forget(t.id);
  if (stopped()) return how;
  if (made.strip) {
    await api.savePreview(t.id, made.strip, t.object);
    madeListeners.forEach((l) => l(t.id, 'strip'));
  }
  if (needTiny) {
    if (made.tiny) {
      await api.saveTiny(t.id, made.tiny, t.object);
      madeListeners.forEach((l) => l(t.id, 'tiny'));
    } else {
      // No video encoder here (the flip-book stands in), or a GIF that doesn't move.
      await api.tinyFailed(t.id).catch(() => {});
    }
  }
  return `${how ? how + '+' : ''}window ${Math.round(performance.now() - t0)} ms`;
}

/** Set by App: the ring's "Stop" makes no more clips until the vault is opened next time. */
let stopAsker: (() => void) | null = null;
export function setPreviewStopper(f: (() => void) | null) {
  stopAsker = f;
}

/** Makes strips and clips, one video or GIF at a time, in the background. Stops on lock. */
export function startPreviewMaker(): () => void {
  if (running) return stopFn ?? (() => {});
  running = true;
  let stopped = false;
  const sleep = (ms: number) =>
    new Promise<void>((r) => {
      if (hurry) return r();
      const t = setTimeout(r, ms);
      wake = () => {
        clearTimeout(t);
        r();
      };
    });
  const job = loopJob('previews', {
    label: 'Making preview clips', unit: '', left: () => jobsApi.backgroundLeft().then((l) => l.previews),
    cancel: () => stopAsker?.(), cancelLabel: 'Stop',
  });
  (async () => {
    let counted = -Infinity;
    while (!stopped) {
      // Asked again for each one: what is on screen may have changed meanwhile.
      hurry = false;
      let t: PreviewTask | undefined;
      try {
        t = (await api.previewsNeeded(1 + retries.size, [...prefer.slice(0, covers.size ? 48 : 64), ...covers.keys()].slice(0, 64))).find((x) => !retries.resting(x.id));
      } catch {
        break; // locked
      }
      if (!t) {
        job.idle();
        counted = -Infinity;
        await sleep(15_000);
        continue;
      }
      if (performance.now() - counted > 10_000) {
        counted = performance.now();
        job.batch();
      }
      const urgent = t.noClip && prefer.includes(t.id);
      // Not while the window is minimised or hidden (nothing would be drawn).
      await whenPreviewsMayRun(() => stopped);
      // Nor while you are using it (bgpace.ts); a tile you look at that has no clip waits a second at most.
      await giveWay(() => stopped || (hurry && !urgent), urgent);
      if (stopped) break;
      if (hurry && !urgent) continue;
      const t0 = performance.now();
      try {
        const how = await makeFor(t, () => stopped);
        makerLog.push({ id: t.id, ms: Math.round(performance.now() - t0), how });
        if (makerLog.length > 50) makerLog.shift();
      } catch {
        // Saving failed (locked, the drive is full?): tried again, not at once.
        retries.again(t.id);
      }
      job.step();
      if (stopped) break;
      // A rest so the window stays smooth (cut short when a tile without a clip comes on screen).
      await sleep(restAfter(performance.now() - t0, watching(), urgent));
    }
    job.idle();
    // (Stopped: another one may be running by now.)
    if (!stopped) running = false;
  })();
  stopFn = () => {
    stopped = true;
    running = false;
    wake?.();
  };
  return stopFn;
}

// ---- flip-books (frame strips played by one shared timer) ------------------------------------

const clipEls = new Set<HTMLElement>();
let ticker: ReturnType<typeof setInterval> | null = null;

function frameAt(): number {
  return Math.floor(performance.now() / (1000 / CLIP_FPS)) % FRAMES;
}

export function framePosition(i: number): string {
  const c = i % COLS;
  const r = Math.floor(i / COLS);
  return `${(c * 100) / (COLS - 1)}% ${(r * 100) / (ROWS - 1)}%`;
}

function ensureTicker() {
  if (ticker || previewsPaused()) return;
  ticker = setInterval(() => {
    if (!clipEls.size || previewsPaused()) {
      clearInterval(ticker!);
      ticker = null;
      return;
    }
    const pos = framePosition(frameAt());
    for (const el of clipEls) {
      if (el.isConnected) el.style.backgroundPosition = pos;
      else clipEls.delete(el);
    }
  }, 1000 / CLIP_FPS);
}
onPreviewsPaused((paused) => {
  if (!paused && clipEls.size) ensureTicker();
});

/** Ref callback for a flip-book element: one shared timer moves every flip-book on screen. */
export function playClip(el: HTMLElement | null) {
  if (!el) return;
  clipEls.add(el);
  el.style.backgroundPosition = framePosition(frameAt());
  ensureTicker();
}
export function stopClip(el: HTMLElement) {
  clipEls.delete(el);
}

// ---- which stand-ins exist (also those made while browsing) ----------------------------------

let madeNow = new Map<number, Set<PreviewKind>>();
/** How many times each item's clip was made since the vault was opened. Never back to 0 while the window is open: an address must not come back with something else behind it. */
const clipCount = new Map<number, number>();
/** For `tinyUrl`: which clip of this item it is (a clip made again has a new address). */
export const clipVersion = (id: number) => clipCount.get(id) ?? 0;
const madeSubs = new Set<() => void>();
onVaultClosed(() => {
  madeNow = new Map();
  prefer = [];
  missing = [];
  madeSubs.forEach((s) => s());
});
onPreviewMade((id, kind) => {
  if (kind === 'tiny') clipCount.set(id, clipVersion(id) + 1);
  const next = new Map(madeNow);
  next.set(id, new Set([...(next.get(id) ?? []), kind]));
  madeNow = next;
  madeSubs.forEach((s) => s());
});

/** Strips and tiny clips made since the lists were loaded. */
export function useMadePreviews(): Map<number, Set<PreviewKind>> {
  return useSyncExternalStore(
    (cb) => {
      madeSubs.add(cb);
      return () => madeSubs.delete(cb);
    },
    () => madeNow,
  );
}
