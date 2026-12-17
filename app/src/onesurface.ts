// One expensive thing shared by whoever needs it next (the 3D photos' drawing
// surface: a canvas with its WebGL textures). It is kept between users, because
// making a new one for each picture made some graphics cards flash white; but what
// is in it (the last picture, decrypted) must not stay for ever: it is let go a
// minute after its last use, and at once when the vault locks.

/** Kept this long after the last use (ms). */
export const KEEP_MS = 60_000;

export class OneShared<T> {
  private thing: T | null = null;
  private busy = false;
  /** Let go as soon as it comes back (the vault locked while it was in use). */
  private doomed = false;
  private timer: ReturnType<typeof setTimeout> | null = null;

  constructor(private readonly free: (t: T) => void, private readonly keepMs = KEEP_MS) {}

  /** The kept one, if it's free and still `usable` (in use from now on: give it back). */
  take(usable: (t: T) => boolean): T | null {
    if (!this.thing || this.busy || !usable(this.thing)) return null;
    this.stopTimer();
    this.busy = true;
    return this.thing;
  }

  /** Something in use has this place already: a new one belongs to its user alone. */
  get taken(): boolean {
    return !!this.thing && this.busy;
  }

  /** A new one, made by its first user (in use from now on). Replaces one that stopped working. */
  put(t: T) {
    this.stopTimer();
    this.thing = t;
    this.busy = true;
    this.doomed = false;
  }

  /** Its user is done with it. */
  giveBack(t: T) {
    if (t !== this.thing) return;
    this.busy = false;
    if (this.doomed) return this.drop();
    this.stopTimer();
    this.timer = setTimeout(() => {
      this.timer = null;
      this.drop();
    }, this.keepMs);
  }

  /** It stopped working (the graphics card took it back): forgotten, not freed. */
  lost(t: T) {
    if (t !== this.thing) return;
    this.stopTimer();
    this.thing = null;
    this.busy = false;
    this.doomed = false;
  }

  /** Let go now (in use: as soon as it's given back). */
  drop() {
    this.stopTimer();
    if (!this.thing) return;
    if (this.busy) {
      this.doomed = true;
      return;
    }
    const t = this.thing;
    this.thing = null;
    this.doomed = false;
    this.free(t);
  }

  private stopTimer() {
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
  }
}
