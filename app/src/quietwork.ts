// AI work nobody waits for on screen (preparing 3D for pictures and videos) and
// something moving that is being watched don't go together: every picture drawn
// would stutter, however short the rests are. So between two pieces of such work it
// waits until nothing moving is watched any more, and says so in its progress line.

import { unseen, watching, whileNobodyWatches } from './bgpace';

/** In a job's progress line meanwhile. */
export const WAITS = 'waiting while something plays';

/**
 * Returns once nothing moving is watched (at once when nothing is), or `stopped()`. `say`: told when it begins
 * to wait and when that is over. A window nobody can see has nothing that could stutter: no waiting then.
 */
export async function whenUnwatched(stopped: () => boolean, say: (waiting: boolean) => void = () => {}): Promise<void> {
  const over = () => stopped() || unseen();
  if (over() || !watching()) return;
  say(true);
  try {
    await whileNobodyWatches(over);
  } finally {
    say(false);
  }
}
