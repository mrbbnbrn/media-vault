// Which 3D model suits this PC: the words under each model in the choosers.
// The sizes and times are measured while the models run here (gpuroom.rs).

import type { ModelFit } from './api';

/** A model as the choosers list it. */
export interface Choosable {
  id: string;
  name: string;
  installed: boolean;
  problem: string | null;
  zip?: string | null;
}

const secs = (ms: number) => (ms < 95 ? `${(ms / 1000).toFixed(2)} s` : ms < 9950 ? `${(ms / 1000).toFixed(1)} s` : `${Math.round(ms / 1000)} s`);

/** "Takes 0.4 s per picture here (graphics card)": as measured on this PC; '' before it has run. */
export function timeText(f: ModelFit | undefined): string {
  if (!f) return '';
  if (f.ms) return `Takes ${secs(f.ms)} per picture here (graphics card)`;
  if (f.cpuMs) return `Takes ${secs(f.cpuMs)} per picture here (processor)`;
  return '';
}

export interface Suggestion {
  id: string;
  name: string;
  /** It's there: can be picked now. Otherwise the download to get. */
  installed: boolean;
  zip: string | null;
  /** Same pictures, half the memory (the half-precision twin). */
  twin: boolean;
}

/**
 * The model to use instead of `current` when that one doesn't fit on the graphics card:
 * its half-precision twin (the same pictures in about half the room, installed or not),
 * else another installed one that fits. null: `current` is fine, or nothing better is known.
 */
export function suggestInstead(models: Choosable[], fit: ModelFit[], current: string): Suggestion | null {
  const of = (id: string) => fit.find((f) => f.model === id);
  if (of(current)?.fits !== false) return null;
  const fitsHere = (id: string) => of(id)?.fits !== false;
  const usable = (m: Choosable) => m.installed && !m.problem;
  const as = (m: Choosable, twin: boolean): Suggestion => ({ id: m.id, name: m.name, installed: m.installed, zip: m.zip ?? null, twin });
  const twin = models.find((m) => m.id === `${current}-fp16`);
  if (twin && fitsHere(twin.id) && (usable(twin) || (!twin.installed && twin.zip))) return as(twin, true);
  // Measured ones first: of them it's known that they fit.
  const others = models.filter((m) => m.id !== current && usable(m) && fitsHere(m.id));
  const best = others.find((m) => (of(m.id)?.needMb ?? 0) > 0) ?? others[0];
  return best ? as(best, false) : null;
}
