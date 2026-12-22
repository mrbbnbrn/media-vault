// "Remove camera info, location and dates": some formats go out as they are. What is said about it at the end of an
// export, an encrypted archive or a drag out of the window.

import { count } from './text';

/** Formats that can hold such things and can't be cleaned (Rust has the same list: stripmeta.rs KEEPS_INFO). */
const KEEPS = /\.(heic|heif|hif|avif|tiff?|dng|cr2|cr3|nef|arw|orf|rw2|raf|pef|srw|mkv|webm|avi|3gp|3g2|m2?ts|wmv)$/i;

/** "12 files still hold their camera info (HEIC, MKV)"; null when none does. `kept`: how many of each kind. */
export function infoKeptText(kept: Record<string, number> | undefined): string | null {
  const kinds = Object.keys(kept ?? {}).sort((a, b) => kept![b] - kept![a]);
  if (!kinds.length) return null;
  const n = kinds.reduce((s, k) => s + kept![k], 0);
  return `${count(n)} ${n === 1 ? 'file still holds its' : 'files still hold their'} camera info (${kinds.slice(0, 4).join(', ')}${kinds.length > 4 ? '…' : ''}): that kind can’t be cleaned`;
}

/** The same, counted from the names. */
export function infoKeptBy(names: string[]): Record<string, number> {
  const out: Record<string, number> = {};
  for (const n of names) {
    const ext = KEEPS.exec(n)?.[1].toUpperCase();
    if (ext) out[ext] = (out[ext] ?? 0) + 1;
  }
  return out;
}
