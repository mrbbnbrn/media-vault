// Work handed on without waiting for it, whose results must still be dealt with
// one after another, in the order it was handed on (video3d.ts: the worker
// finishes frames while the graphics card is already on the next ones; their
// pieces must be saved in order). The first thing that goes wrong stops the rest
// and comes out at the next `room` or `drained`.

export class Conveyor<T> {
  private tail: Promise<void> = Promise.resolve();
  private error: { why: unknown } | null = null;
  private waiters: (() => void)[] = [];
  private count = 0;

  constructor(private readonly take: (r: T) => Promise<void> | void) {}

  /** Handed on and not dealt with yet. */
  get waiting(): number {
    return this.count;
  }

  add(job: Promise<T>) {
    this.count++;
    // (It may fail before its turn comes: that is noticed then.)
    job.catch(() => {});
    this.tail = this.tail
      .then(() => job)
      .then((r) => (this.error ? undefined : this.take(r)))
      .catch((why) => {
        this.error ??= { why };
      })
      .then(() => {
        this.count--;
        const w = this.waiters;
        this.waiters = [];
        w.forEach((f) => f());
      });
  }

  /** Waits until at most `max` are waiting (or `stop` says so, looked at whenever one is dealt with). */
  async room(max: number, stop: () => boolean = () => false): Promise<void> {
    while (this.count > max && !this.error && !stop()) await new Promise<void>((r) => this.waiters.push(r));
    this.check();
  }

  /** Waits until everything is dealt with. */
  async drained(): Promise<void> {
    await this.room(0);
  }

  private check() {
    if (this.error) throw this.error.why;
  }
}
