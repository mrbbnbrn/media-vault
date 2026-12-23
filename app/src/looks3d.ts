// The 3D menu's looks (components/Panel3D.tsx): a look sets every 3D choice at once. Built-in ones, and
// your own (saved in the settings with their amounts). Also the few choices of the menu that stand for
// several settings: how it moves, how edges are cut, and what is behind things.

import type { ViewerSettings } from './api';
import { motionChoice } from './depth';
import type { CameraChoice } from './motions';

export type Set3d = Partial<ViewerSettings>;
export type Move3d = 'still' | 'self' | 'mouse' | 'wiggle';
export type Edges3d = 'soft' | 'outline' | 'crisp';
export type Behind3d = 'stretch' | 'fill' | 'fine';

/** What a built-in look sets: every switch, the motion and its amounts. */
const PLAIN = {
  depthAuto: true, depthMouse: false, depthWiggle: false, depthShape: 'random', depthSmart: false,
  depthAmount: 1, depthMotion: 1, depthSpeed: 1, depthAutoAmount: true, depthSharp: false,
  depthLift: false, depthFocus: false, depthSubjectOnly: false, depthBorder: false, depthBeat: false,
  depthCrisp: false, depthEdges3d: false, depthLayered: false, depthFillSharp: false,
} satisfies Set3d;
/** The finer amounts: your own looks keep them too; "Reset this look" puts them back as designed. */
const FINER = {
  depthReact: 1, depthLiftAmount: 1, depthFocusOn: 'subject', depthFocusPull: 'off', depthFocusPullSec: 1.5, depthFocusBlur: 0.4, depthFocusRange: 0.3,
  depthFocusRound: false, depthFocusMini: false, depthBorderSize: 0.08, depthBorderUse: 'zoom', depthBeatKind: 'push', depthBeatAmount: 1,
  depthWiggleViews: 3, depthWiggleSpeed: 5, depthWiggleOrder: 'bounce', depthWiggleDir: 'side', depthWiggleSmooth: false,
  depthEdges: 0, depthEdgesStrength: 0.7,
} satisfies Set3d;
type Key3d = keyof typeof PLAIN | keyof typeof FINER;
const PLAIN_KEYS = Object.keys(PLAIN) as (keyof typeof PLAIN)[];
export const KEYS_3D = [...PLAIN_KEYS, ...Object.keys(FINER)] as Key3d[];

export type LookId = 'calm' | 'clean' | 'portrait' | 'popout' | 'wiggle' | 'real';
const CUT: Set3d = { depthCrisp: true, depthLayered: true, depthFillSharp: true };
export const LOOKS_3D: { id: LookId; name: string; text: string; set: Set3d }[] = [
  { id: 'calm', name: 'Calm', text: 'Rocks softly and slowly, with soft edges.', set: { depthShape: 'float', depthMotion: 0.7, depthSpeed: 0.7 } },
  { id: 'clean', name: 'Clean', text: 'Crisp edges, and the background filled in.', set: { ...CUT, depthSmart: true } },
  { id: 'portrait', name: 'Portrait', text: 'Circles the subject before a soft background.', set: { ...CUT, depthShape: 'orbit', depthLift: true, depthFocus: true } },
  { id: 'popout', name: 'Pop-out', text: 'The subject moves off a still background.',
    set: { depthShape: 'slide', depthAmount: 1.5, depthEdges3d: true, depthLayered: true, depthSubjectOnly: true, depthLift: true } },
  { id: 'wiggle', name: 'Wiggle', text: 'Jumps between viewpoints, like old 3D cameras.', set: { depthWiggle: true, depthCrisp: true, depthLayered: true } },
  { id: 'real', name: 'Real 3D', text: "A real 3D scene, made by Apple's SHARP.", set: { depthSharp: true, depthSmart: true } },
];
/** Your own looks are called this in the settings: "my:" and the name. */
export const myLook = (name: string) => `my:${name}`;
export const LOOK_NAME = 24;
export const MOST_LOOKS = 12;

/** The 3D settings as they are now, to go back to or to save as a look. */
export function set3d(p: ViewerSettings): Set3d {
  return Object.fromEntries(KEYS_3D.map((k) => [k, p[k]])) as Set3d;
}

/** What a look sets (null: there is no such look any more). `sharpFill`: MI-GAN or LaMa is the background fill (Sharper fill needs one). */
export function lookSet(p: ViewerSettings, look: string, sharpFill: boolean): Set3d | null {
  const own = (p.depthLooks ?? []).find((l) => myLook(l.name) === look);
  if (own) {
    // (Only what is a 3D setting: the file may have been changed by hand.)
    const has = Object.fromEntries(KEYS_3D.filter((k) => own.set[k] !== undefined && typeof own.set[k] === typeof { ...PLAIN, ...FINER }[k]).map((k) => [k, own.set[k]]));
    return { ...PLAIN, ...FINER, ...has };
  }
  const l = LOOKS_3D.find((x) => x.id === look);
  if (!l) return null;
  const set: Set3d = { ...PLAIN, ...l.set };
  if (!sharpFill) set.depthFillSharp = false;
  return set;
}
/** The same with the finer amounts as designed (your own looks have their own). */
export const lookReset = (p: ViewerSettings, look: string, sharpFill: boolean): Set3d | null => {
  const s = lookSet(p, look, sharpFill);
  return s && { ...FINER, ...s };
};

const same = (a: unknown, b: unknown) => (typeof a === 'number' && typeof b === 'number' ? Math.abs(a - b) < 1e-6 : a === b);
const differs = (p: ViewerSettings, set: Set3d) => (Object.keys(set) as Key3d[]).some((k) => !same(p[k] ?? { ...PLAIN, ...FINER }[k], set[k]));

/** The look the settings come from: its name, and whether something was changed since. Null: none was picked yet. */
export function lookNow(p: ViewerSettings, sharpFill: boolean): { id: string; name: string; changed: boolean } | null {
  const id = p.depthLook ?? '';
  const set = lookSet(p, id, sharpFill);
  if (!set) return null;
  const name = LOOKS_3D.find((l) => l.id === id)?.name ?? id.slice(3);
  return { id, name, changed: differs(p, set) };
}

/** How the picture moves now. (Wiggle wins over the mouse, the mouse over the gentle motion, as in the viewer.) `moving`: a video or GIF (no Wiggle there). */
export function moveOf(p: ViewerSettings, moving = false): Move3d {
  return p.depthWiggle && !moving ? 'wiggle' : p.depthMouse ? 'mouse' : p.depthAuto ? 'self' : 'still';
}
export const MOVES: Record<Move3d, Set3d> = {
  still: { depthAuto: false, depthMouse: false, depthWiggle: false },
  self: { depthAuto: true, depthMouse: false, depthWiggle: false },
  mouse: { depthMouse: true, depthWiggle: false },
  wiggle: { depthWiggle: true, depthMouse: false },
};

/** The same on a video or GIF, which has neither Wiggle nor Smart camera: the pictures' choice of those stays. (And 3D is on there then.) */
export const forMoving = (s: Set3d): Set3d => {
  const { depthWiggle: _w, depthSmart: _s, ...rest } = s;
  return { ...rest, depthMoving: true };
};

/** Changes one after another, each from what the last one left (a look may first ask which models are there). At once when nothing is under way. */
let busy: Promise<unknown> | null = null;
export function inTurn<T>(change: () => Promise<T>): Promise<T> {
  const p = busy ? busy.then(change, change) : change();
  const mine: Promise<unknown> = p.catch(() => {}).then(() => {
    if (busy === mine) busy = null;
  });
  busy = mine;
  return p;
}

export const cameraOf = (p: ViewerSettings, moving = false): CameraChoice => (p.depthSmart && !moving ? 'smart' : motionChoice(p.depthShape));
export const cameraSet = (c: CameraChoice): Set3d => (c === 'smart' ? { depthSmart: true } : { depthSmart: false, depthShape: c });

export const edgesOf = (p: ViewerSettings): Edges3d => (p.depthCrisp ? 'crisp' : p.depthEdges3d ? 'outline' : 'soft');
export const EDGES: Record<Edges3d, Set3d> = {
  soft: { depthCrisp: false, depthEdges3d: false },
  outline: { depthCrisp: false, depthEdges3d: true },
  crisp: { depthCrisp: true },
};
export const behindOf = (p: ViewerSettings, sharpFill: boolean): Behind3d => (!p.depthLayered ? 'stretch' : p.depthFillSharp && sharpFill ? 'fine' : 'fill');
export const BEHIND: Record<Behind3d, Set3d> = {
  stretch: { depthLayered: false, depthFillSharp: false },
  fill: { depthLayered: true, depthFillSharp: false },
  fine: { depthLayered: true, depthFillSharp: true },
};

/** Something in 3D is chosen (whether it is switched off for now or not). */
export function any3d(p: ViewerSettings): boolean {
  return !!(p.depthAuto || p.depthMouse || p.depthWiggle || p.depthLift || p.depthFocus);
}
/** 3D shows on what is open: a picture, or a video or GIF (those have their own switch). */
export const on3d = (p: ViewerSettings, moving: boolean): boolean => !p.depthOff && (moving ? !!p.depthMoving && !!(p.depthAuto || p.depthMouse) : any3d(p));

/** Everything in 3D off, for a while (the menu's switch): the settings as the viewer uses them then. */
const OFF: Set3d = {
  depthAuto: false, depthMouse: false, depthWiggle: false, depthMoving: false, depthBeat: false, depthLift: false, depthFocus: false, depthSubjectOnly: false,
  depthBorder: false, depthCrisp: false, depthEdges3d: false, depthLayered: false, depthSharp: false,
};
/**
 * The settings the viewer draws with: with the menu's switch off nothing in 3D is on (what was chosen is kept).
 * `trying`: a camera motion pointed at in the chooser, shown instead of the one that is set.
 */
export function shown3d(p: ViewerSettings, trying: CameraChoice | null): ViewerSettings {
  if (trying) return { ...p, ...MOVES.self, ...cameraSet(trying) };
  return p.depthOff ? { ...p, ...OFF } : p;
}
