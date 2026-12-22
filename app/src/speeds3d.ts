// How long the 3D work really takes on this computer, learnt while it runs, so
// the times shown before a long job are honest: the middle of the last few runs
// (the first one after a pause also loads the model). Kept between sessions;
// only model names, sizes and milliseconds, nothing about any picture.

import { getSwitch, setSwitch } from './switches';

const STORE = 'mv-3d-speeds';
const LAST = 9;
/** How many runs before it counts (one may have loaded the model). */
const ENOUGH = 3;

/** The names one still picture's times are kept under (reading and decoding it included). */
export const stillSpeed = {
  depth: (s: { model: string; side: number }) => `still:depth:${s.model}@${s.side}`,
  outline: (s: { model: string; side: number }) => `still:outline:${s.model}@${s.side}`,
};

const runs = new Map<string, number[]>();
let saved: Record<string, number> | null = null;
let timer: ReturnType<typeof setTimeout> | null = null;

function load(): Record<string, number> {
  if (saved) return saved;
  saved = {};
  try {
    const o = JSON.parse(getSwitch(STORE) ?? '{}') as unknown;
    if (o && typeof o === 'object') for (const [k, v] of Object.entries(o)) if (typeof v === 'number' && v > 0 && Number.isFinite(v)) saved[k] = v;
  } catch {
    /* nothing learnt yet */
  }
  return saved;
}

function saveSoon() {
  timer ??= setTimeout(() => {
    timer = null;
    try {
      // The most recently used ones are enough (they are written last).
      setSwitch(STORE, JSON.stringify(Object.fromEntries(Object.entries(load()).slice(-80))));
    } catch {
      /* not remembered, fine */
    }
  }, 2000);
}

const middle = (xs: number[]) => [...xs].sort((a, b) => a - b)[Math.floor(xs.length / 2)];

/** One run of `what` took this long (ms). */
export function noteMs(what: string, ms: number) {
  if (!(ms > 0) || !Number.isFinite(ms)) return;
  const l = runs.get(what) ?? [];
  l.push(ms);
  if (l.length > LAST) l.shift();
  runs.set(what, l);
  if (l.length < ENOUGH) return;
  const s = load();
  delete s[what];
  s[what] = Math.round(middle(l) * 10) / 10;
  saveSoon();
}

/** How long one run of `what` takes here (ms; null: not known yet). */
export function knownMs(what: string): number | null {
  return load()[what] ?? null;
}

/** Tests: start over. */
export function resetSpeeds() {
  runs.clear();
  saved = {};
  if (timer) clearTimeout(timer);
  timer = null;
}
