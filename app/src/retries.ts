// Second chances for background work on one item (thumbnails, preview clips).
// A failure can be a passing one (the library was busy for half a minute, the
// PC was), so it is tried again a little later, a few times, before the item
// is marked as one that has no picture.

/** Worth trying again later: the wait was too long or the connection broke, not "this file can't be read". */
export function passing(e: unknown): boolean {
  const m = e instanceof Error ? e.message : String(e);
  return /^(timeout|network)\b/i.test(m) || /failed to fetch/i.test(m);
}

/** What went wrong with a <video>, said so that `passing` can tell. */
export function mediaError(v: HTMLMediaElement): Error {
  const code = v.error?.code;
  // MEDIA_ERR_NETWORK: the file didn't arrive whole; the rest: it can't be read or decoded here.
  return new Error(code === 2 ? 'network' : `unsupported${code ? ` (${code})` : ''}`);
}

export class Retries {
  private failed = new Map<number, { times: number; at: number }>();

  /** `times`: failures before giving up; `wait`: rest before the next try, longer each time (ms). */
  constructor(private times = 3, private wait = 60_000, private now: () => number = Date.now) {}

  /** Failed a moment ago: not its turn yet. */
  resting(id: number): boolean {
    const f = this.failed.get(id);
    return !!f && this.now() - f.at < this.wait * f.times;
  }

  /** It failed for a passing reason: true = it is tried again later, false = that was the last time. */
  again(id: number): boolean {
    const times = (this.failed.get(id)?.times ?? 0) + 1;
    if (times >= this.times) {
      this.failed.delete(id);
      return false;
    }
    this.failed.set(id, { times, at: this.now() });
    return true;
  }

  /** Done, or given up. */
  forget(id: number) {
    this.failed.delete(id);
  }

  /** How many have failed so far (so many more are asked for, to find others to do meanwhile). */
  get size(): number {
    return this.failed.size;
  }
}
