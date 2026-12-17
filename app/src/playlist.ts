// Play order for the viewer, slideshows and multi-screen panels.
//
// Orders: name, the picture's date (taken, else the file's date), date added, size, shuffle (each item once per round),
// fully random, and weighted random (an item with weight 5 comes up about
// five times as often as one with weight 1; weight 0 never comes up).

/** `listed`: the order the list came in (Continue watching, Find similar, the timeline: pages with an order of their own). */
export type Order = 'nameAsc' | 'nameDesc' | 'newest' | 'oldest' | 'added' | 'largest' | 'listed' | 'shuffle' | 'random' | 'weighted';
export type Repeat = 'off' | 'all' | 'one';

export const ORDERS: { id: Order; label: string; hint?: string }[] = [
  { id: 'nameAsc', label: 'Name A–Z' },
  { id: 'nameDesc', label: 'Name Z–A' },
  { id: 'newest', label: 'Date, newest', hint: 'taken, else the file’s date' },
  { id: 'oldest', label: 'Date, oldest' },
  { id: 'added', label: 'Recently added' },
  { id: 'largest', label: 'Size, largest' },
  { id: 'listed', label: 'As listed', hint: 'like the page it came from' },
  { id: 'shuffle', label: 'Shuffle', hint: 'each once' },
  { id: 'random', label: 'Fully random', hint: 'repeats allowed' },
  { id: 'weighted', label: 'Random, some more often', hint: 'as you chose for each' },
];

export interface Entry {
  key: string;
  name: string;
  added: number;
  /** The picture's own date (taken, else the file's date, else when it was added). */
  date?: number;
  size: number;
  /** Missing or invalid weights count as 1. */
  weight?: number;
}

export type Rng = () => number;

const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' });

export function weightOf(e: Entry): number {
  const w = e.weight;
  return typeof w === 'number' && Number.isFinite(w) && w >= 0 ? w : 1;
}

export function sorted<T extends Entry>(entries: T[], order: Order): T[] {
  const a = [...entries];
  switch (order) {
    case 'nameAsc':
      return a.sort((x, y) => collator.compare(x.name, y.name));
    case 'nameDesc':
      return a.sort((x, y) => collator.compare(y.name, x.name));
    case 'newest':
      return a.sort((x, y) => (y.date ?? y.added) - (x.date ?? x.added) || collator.compare(x.name, y.name));
    case 'oldest':
      return a.sort((x, y) => (x.date ?? x.added) - (y.date ?? y.added) || collator.compare(x.name, y.name));
    case 'added':
      return a.sort((x, y) => y.added - x.added || collator.compare(x.name, y.name));
    case 'largest':
      return a.sort((x, y) => y.size - x.size);
    default:
      return a;
  }
}

export function shuffled<T>(items: T[], rng: Rng): T[] {
  const a = [...items];
  for (let i = a.length - 1; i > 0; i--) {
    const j = Math.floor(rng() * (i + 1));
    [a[i], a[j]] = [a[j], a[i]];
  }
  return a;
}

/**
 * Pick an index with probability proportional to its weight. `avoid` (the
 * item just shown) is skipped when anything else can be picked, so the same
 * file never plays twice in a row.
 */
export function weightedPick(weights: number[], rng: Rng, avoid = -1): number {
  const usable = weights.map((w, i) => (i === avoid ? 0 : w));
  let total = usable.reduce((s, w) => s + w, 0);
  if (total <= 0) {
    if (avoid >= 0 && weights[avoid] > 0) return avoid;
    return -1;
  }
  let r = rng() * total;
  for (let i = 0; i < usable.length; i++) {
    if (usable[i] <= 0) continue;
    r -= usable[i];
    if (r < 0) return i;
  }
  // Floating-point edge: return the last usable item.
  for (let i = usable.length - 1; i >= 0; i--) if (usable[i] > 0) return i;
  total = 0;
  return -1;
}

const isRandomish = (o: Order) => o === 'random' || o === 'weighted';

/** The same number twice in a row only once (what was between them is gone). */
const oncePerRun = (l: number[]) => l.filter((p, k) => k === 0 || l[k - 1] !== p);

export class Playlist<T extends Entry = Entry> {
  private seq: T[] = [];
  private pos = -1;
  private history: number[] = []; // positions/indices visited (random modes)
  /** Random modes: the next ones already chosen, so they can be decoded ahead like any other order. */
  private ahead: number[] = [];
  private items: T[];

  constructor(
    items: T[],
    private order: Order,
    public repeat: Repeat = 'all',
    startKey?: string,
    private rng: Rng = Math.random,
  ) {
    this.items = items;
    this.rebuild(startKey);
  }

  get length(): number {
    return this.items.length;
  }

  get orderName(): Order {
    return this.order;
  }

  private rebuild(keepKey?: string) {
    this.history = [];
    this.ahead = [];
    if (isRandomish(this.order)) {
      this.seq = this.items;
      const i = keepKey ? this.items.findIndex((x) => x.key === keepKey) : -1;
      this.pos = i >= 0 ? i : this.pick(-1);
    } else {
      let s = this.order === 'shuffle' ? shuffled(this.items, this.rng) : sorted(this.items, this.order);
      if (keepKey && this.order === 'shuffle') {
        // Start the shuffled round with the item that is showing now.
        const i = s.findIndex((x) => x.key === keepKey);
        if (i > 0) s = [s[i], ...s.slice(0, i), ...s.slice(i + 1)];
      }
      this.seq = s;
      const i = keepKey ? s.findIndex((x) => x.key === keepKey) : -1;
      this.pos = s.length ? Math.max(0, i) : -1;
    }
    if (this.pos >= 0) this.history.push(this.pos);
  }

  private pick(avoid: number): number {
    if (!this.items.length) return -1;
    if (this.order === 'weighted') return weightedPick(this.items.map(weightOf), this.rng, avoid);
    if (this.items.length === 1) return 0;
    let i = Math.floor(this.rng() * (this.items.length - 1));
    if (avoid >= 0 && i >= avoid) i += 1;
    return i;
  }

  current(): T | null {
    return this.pos >= 0 ? (this.seq[this.pos] ?? null) : null;
  }

  setOrder(order: Order) {
    const key = this.current()?.key;
    this.order = order;
    this.rebuild(key);
  }

  /**
   * Take an item out (deleted while it shows, or an undo took it away): everything else
   * stays as it is — the round of a shuffle, what was shown before, the next ones already
   * chosen. If it was the current one, the next one takes its place (at the end: the one before).
   */
  remove(key: string): T | null {
    const i = this.items.findIndex((x) => x.key === key);
    if (i < 0) return this.current();
    this.items = this.items.filter((x) => x.key !== key);
    if (isRandomish(this.order)) {
      this.seq = this.items;
      const was = this.pos === i;
      const without = (l: number[]) => oncePerRun(l.filter((p) => p !== i).map((p) => (p > i ? p - 1 : p)));
      this.history = without(this.history);
      this.ahead = without(this.ahead);
      if (!was) {
        if (this.pos > i) this.pos -= 1;
        return this.current();
      }
      const last = this.history[this.history.length - 1] ?? -1;
      const next = this.ahead.length ? this.ahead.shift()! : this.pick(last);
      this.pos = next >= 0 ? next : last;
      if (this.pos >= 0 && this.pos !== last) this.history.push(this.pos);
      return this.current();
    }
    const at = this.seq.findIndex((x) => x.key === key);
    this.seq = this.seq.filter((x) => x.key !== key);
    if (at < this.pos) this.pos -= 1;
    this.pos = Math.min(this.pos, this.seq.length - 1);
    return this.current();
  }

  /**
   * An item came back (undo of a delete) and shows again; the one that was showing comes
   * next (sorted orders: both at their own places). `items` = the whole list with it in;
   * `show` false: it goes back in, but what shows now stays.
   */
  insert(key: string, items: T[], show = true): T | null {
    const item = items.find((x) => x.key === key);
    if (!item) return this.current();
    if (!show && this.pos >= 0) {
      const stay = this.current()!.key;
      const history = this.history.map((p) => this.seq[p]?.key);
      const ahead = this.ahead.map((p) => this.seq[p]?.key);
      this.insert(key, items);
      // (A shuffle has it just before the one on screen: Previous goes to it.)
      const place = new Map(this.seq.map((x, i) => [x.key, i]));
      this.pos = place.get(stay)!;
      if (isRandomish(this.order)) {
        this.history = history.map((k) => place.get(k)!);
        this.ahead = ahead.map((k) => place.get(k)!);
      }
      return this.current();
    }
    if (isRandomish(this.order)) {
      const place = new Map(items.map((x, i) => [x.key, i]));
      const moved = (l: number[]) => l.map((p) => place.get(this.seq[p].key) ?? -1).filter((p) => p >= 0);
      this.history = moved(this.history);
      this.ahead = moved(this.pos >= 0 ? [this.pos, ...this.ahead] : this.ahead);
      this.items = items;
      this.seq = items;
      this.pos = place.get(key)!;
      this.history.push(this.pos);
      return this.current();
    }
    this.items = items;
    if (this.order === 'shuffle') {
      const at = Math.max(0, this.pos);
      this.seq = [...this.seq.slice(0, at), item, ...this.seq.slice(at)];
      this.pos = at;
    } else {
      this.seq = sorted(items, this.order);
      this.pos = this.seq.findIndex((x) => x.key === key);
    }
    return this.current();
  }

  /**
   * Move forward. `auto` = the slideshow advancing by itself (repeat-one
   * replays the same item); a manual skip always moves on.
   * Returns null when the end is reached with repeat off (nothing changes).
   */
  next(auto = false): T | null {
    if (this.pos < 0) return null;
    if (auto && this.repeat === 'one') return this.current();
    if (isRandomish(this.order)) {
      const p = this.ahead.length ? this.ahead.shift()! : this.pick(this.pos);
      if (p < 0) return null;
      this.pos = p;
      this.history.push(p);
      if (this.history.length > 500) this.history.shift();
      return this.current();
    }
    if (this.pos + 1 < this.seq.length) {
      this.pos += 1;
      return this.current();
    }
    if (this.repeat === 'off') return null;
    // Start again from the beginning; a shuffle gets a fresh order, without
    // repeating the last item first.
    if (this.order === 'shuffle' && this.seq.length > 1) {
      const last = this.seq[this.pos];
      let s = shuffled(this.items, this.rng);
      if (s[0].key === last.key) s = [...s.slice(1), s[0]];
      this.seq = s;
    }
    this.pos = 0;
    return this.current();
  }

  /** Move back; null when there is nothing before this one (nothing changes). */
  prev(): T | null {
    if (this.pos < 0) return null;
    if (isRandomish(this.order)) {
      if (this.history.length < 2) return null;
      this.ahead = [];
      this.history.pop();
      this.pos = this.history[this.history.length - 1];
      return this.current();
    }
    if (this.pos > 0) this.pos -= 1;
    else if (this.repeat === 'all') this.pos = this.seq.length - 1;
    else return null;
    return this.current();
  }

  /** Back to the start of the order (random modes: a fresh pick). */
  first(): T | null {
    if (!this.items.length) return null;
    this.ahead = [];
    this.pos = isRandomish(this.order) ? this.pick(-1) : 0;
    if (this.pos >= 0) this.history.push(this.pos);
    return this.current();
  }

  /** Jump straight to an item (e.g. clicked in the grid). */
  jump(key: string): T | null {
    this.ahead = [];
    const i = this.seq.findIndex((x) => x.key === key);
    if (i >= 0) {
      this.pos = i;
      this.history.push(i);
    }
    return this.current();
  }

  /** The next `n` items (in random modes: chosen now, so the ones shown next are these). */
  peek(n: number): T[] {
    if (this.pos < 0) return [];
    if (isRandomish(this.order)) {
      // Chosen now (and kept), so Next really goes to them.
      while (this.ahead.length < n && this.items.length > 1) {
        const from = this.ahead.length ? this.ahead[this.ahead.length - 1] : this.pos;
        const p = this.pick(from);
        if (p < 0) break;
        this.ahead.push(p);
      }
      return this.ahead.slice(0, n).map((i) => this.seq[i]);
    }
    const out: T[] = [];
    for (let k = 1; k <= n && k < this.seq.length; k++) {
      const i = this.pos + k;
      if (i < this.seq.length) out.push(this.seq[i]);
      else if (this.repeat === 'all') out.push(this.seq[i - this.seq.length]);
    }
    return out;
  }

  /** The `n` items before this one, nearest first (what prev() would show; in random modes, what was shown before). */
  peekBack(n: number): T[] {
    if (this.pos < 0) return [];
    const out: T[] = [];
    if (isRandomish(this.order)) {
      for (let k = this.history.length - 2; k >= 0 && out.length < n; k--) out.push(this.seq[this.history[k]]);
      return out;
    }
    for (let k = 1; k <= n && k < this.seq.length; k++) {
      const i = this.pos - k;
      if (i >= 0) out.push(this.seq[i]);
      else if (this.repeat === 'all') out.push(this.seq[i + this.seq.length]);
    }
    return out;
  }

  /**
   * Everything from the next one onwards, e.g. to prepare it while idle. In random modes the
   * list as it is: choosing thousands ahead would freeze the window (each weighted pick looks
   * at the whole list) and fix what comes next for good.
   */
  upcoming(): T[] {
    return isRandomish(this.order) ? this.items : this.peek(this.seq.length);
  }

  /** Position for "34 of 214"; -1 in random modes. */
  index(): number {
    return isRandomish(this.order) ? -1 : this.pos;
  }
}

/** Deterministic RNG for tests. */
export function seeded(seed: number): Rng {
  let s = seed >>> 0 || 1;
  return () => {
    s ^= s << 13;
    s >>>= 0;
    s ^= s >>> 17;
    s ^= s << 5;
    s >>>= 0;
    return s / 4294967296;
  };
}
