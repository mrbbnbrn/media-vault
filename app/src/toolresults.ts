// Converting and "Make an animation" run in the background and their windows can
// be closed meanwhile. Then the library says how it went (a message) and shows
// what was made; while the window is open it shows the result itself.

import type { AnimationDone, ConvertDone } from './api';
import type { MessageKind } from './messages';
import { plural } from './undo';

type Tool = 'convert' | 'animation';
const open: Record<Tool, number> = { convert: 0, animation: 0 };

/** The window that started this task is open and will show its result. Returns how to say it closed. */
export function showsResult(tool: Tool): () => void {
  open[tool] += 1;
  let here = true;
  return () => {
    if (here) open[tool] -= 1;
    here = false;
  };
}
export const resultShows = (tool: Tool): boolean => open[tool] > 0;

export function convertText(d: ConvertDone): [string, MessageKind] {
  if (d.error) return [`Converting didn’t work: ${d.error}`, 'problem'];
  const made = d.converted ? `${plural(d.converted, 'new item')} saved next to the original${d.converted === 1 ? '' : 's'}` : 'nothing was converted';
  const gone = d.replaced > 0 ? `, ${plural(d.replaced, 'original')} moved to the trash` : '';
  const failed = d.failed.length ? `. ${plural(d.failed.length, 'item')} couldn’t be converted` : '';
  return [`${d.cancelled ? 'Converting stopped' : 'Converting finished'}: ${made}${gone}${failed}.`, d.failed.length ? 'problem' : 'done'];
}

export function animationText(d: AnimationDone): [string, MessageKind] {
  if (d.error) return [`The animation wasn’t made: ${d.error}`, 'problem'];
  if (d.cancelled) return ['Making the animation was stopped. Nothing was saved.', 'note'];
  const left = d.skipped.length ? ` ${plural(d.skipped.length, 'item')} left out.` : '';
  return [`Animation made: “${d.name}” is in the same folder as the first picture.${left}`, 'done'];
}
