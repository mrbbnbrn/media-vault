// Pictures a 3D model couldn't do just now (the graphics card was full, the
// model was still loading, a file was busy): not asked again at once, so a
// broken model isn't called for every redraw, but after a minute they are,
// instead of staying without 3D until the app restarts.

/** How long a failed picture is left alone. */
export const TRY_AGAIN_MS = 60_000;

export class Failures {
  private at = new Map<string, number>();
  constructor(private now: () => number = () => Date.now()) {}

  note(key: string) {
    this.at.set(key, this.now());
  }
  /** It failed, and long enough ago to try again (then it is forgotten here). */
  due(key: string): boolean {
    const t = this.at.get(key);
    if (t === undefined || this.now() - t < TRY_AGAIN_MS) return false;
    this.at.delete(key);
    return true;
  }
  /** It failed (and nothing has come of it since). */
  has(key: string): boolean {
    return this.at.has(key);
  }
  /** How many failed and wait. */
  get size() {
    return this.at.size;
  }
  clear() {
    this.at.clear();
  }
}
