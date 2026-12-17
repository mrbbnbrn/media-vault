import { describe, expect, it } from 'vitest';
import { Playlist, seeded, sorted, weightedPick, type Entry } from './playlist';

const mk = (name: string, added: number, size = 1, weight?: number): Entry => ({ key: name, name, added, size, weight });
const items = [mk('b2.jpg', 3, 30), mk('a10.jpg', 1, 10), mk('a2.jpg', 2, 20)];

describe('orders', () => {
  it('sorts names naturally and by date and size', () => {
    expect(sorted(items, 'nameAsc').map((x) => x.name)).toEqual(['a2.jpg', 'a10.jpg', 'b2.jpg']);
    expect(sorted(items, 'nameDesc').map((x) => x.name)).toEqual(['b2.jpg', 'a10.jpg', 'a2.jpg']);
    expect(sorted(items, 'newest').map((x) => x.name)).toEqual(['b2.jpg', 'a2.jpg', 'a10.jpg']);
    expect(sorted(items, 'oldest').map((x) => x.name)).toEqual(['a10.jpg', 'a2.jpg', 'b2.jpg']);
    expect(sorted(items, 'largest').map((x) => x.size)).toEqual([30, 20, 10]);
  });

  it('plays in order, stops or repeats at the end', () => {
    const p = new Playlist(items, 'nameAsc', 'off');
    expect(p.current()?.name).toBe('a2.jpg');
    p.next(true);
    p.next(true);
    expect(p.next(true)).toBeNull(); // repeat off: the slideshow ends
    const r = new Playlist(items, 'nameAsc', 'all');
    r.next(); r.next();
    expect(r.next(true)?.name).toBe('a2.jpg'); // repeat all: back to the start
    expect(r.prev()?.name).toBe('b2.jpg');
  });

  it('repeat one replays when advancing by itself but skips manually', () => {
    const p = new Playlist(items, 'nameAsc', 'one');
    expect(p.next(true)?.name).toBe('a2.jpg');
    expect(p.next(false)?.name).toBe('a10.jpg');
  });

  it('starts at a chosen item', () => {
    const p = new Playlist(items, 'nameAsc', 'all', 'b2.jpg');
    expect(p.current()?.name).toBe('b2.jpg');
    expect(p.index()).toBe(2);
  });

  it('shuffle shows every item once per round, never twice in a row across rounds', () => {
    const many = Array.from({ length: 20 }, (_, i) => mk(`f${i}`, i));
    const p = new Playlist(many, 'shuffle', 'all', undefined, seeded(7));
    for (let round = 0; round < 5; round++) {
      const seen = new Set<string>();
      let prev = '';
      for (let i = 0; i < 20; i++) {
        const k = p.current()!.key;
        expect(k).not.toBe(prev);
        seen.add(k);
        prev = k;
        p.next(true);
      }
      expect(seen.size).toBe(20);
    }
  });

  it('random never repeats the same item back to back', () => {
    const p = new Playlist(items, 'random', 'all', undefined, seeded(3));
    let prev = p.current()!.key;
    for (let i = 0; i < 200; i++) {
      const k = p.next(true)!.key;
      expect(k).not.toBe(prev);
      prev = k;
    }
  });

  it('previous retraces random history', () => {
    const p = new Playlist(items, 'random', 'all', undefined, seeded(11));
    const a = p.current()!.key;
    const b = p.next()!.key;
    p.next();
    expect(p.prev()!.key).toBe(b);
    expect(p.prev()!.key).toBe(a);
  });
});

describe('weighted random', () => {
  it('picks in proportion to weight, unset = 1, 0 = never', () => {
    // Weights 5, 1 (unset), 0, 2 → expected shares 5/8, 1/8, 0, 2/8.
    const list = [mk('heavy', 0, 1, 5), mk('normal', 0), mk('never', 0, 1, 0), mk('double', 0, 1, 2)];
    const counts: Record<string, number> = {};
    const rng = seeded(42);
    const n = 80_000;
    for (let i = 0; i < n; i++) {
      const idx = weightedPick(list.map((e) => (e.weight === undefined ? 1 : e.weight)), rng);
      counts[list[idx].key] = (counts[list[idx].key] ?? 0) + 1;
    }
    expect(counts.never).toBeUndefined();
    expect(counts.heavy / n).toBeCloseTo(5 / 8, 1);
    expect(counts.normal / n).toBeCloseTo(1 / 8, 1);
    expect(counts.double / n).toBeCloseTo(2 / 8, 1);
    expect(counts.heavy / counts.normal).toBeGreaterThan(4.5);
    expect(counts.heavy / counts.normal).toBeLessThan(5.5);
  });

  it('heavier items come up more often in a weighted slideshow', () => {
    const list = [mk('heavy', 0, 1, 10), mk('a', 0), mk('b', 0), mk('c', 0)];
    const p = new Playlist(list, 'weighted', 'all', undefined, seeded(5));
    const counts: Record<string, number> = {};
    for (let i = 0; i < 20_000; i++) {
      const k = p.next(true)!.key;
      counts[k] = (counts[k] ?? 0) + 1;
    }
    // Back-to-back repeats are skipped, so with only 4 files "heavy" can show
    // at most every other time (about 45% instead of 10/13) — still about 2.5x
    // as often as each of the others. In bigger folders the effect vanishes.
    expect(counts.heavy).toBeGreaterThan(counts.a * 2.2);
    const big = [mk('heavy', 0, 1, 5), ...Array.from({ length: 200 }, (_, i) => mk(`n${i}`, 0))];
    const q = new Playlist(big, 'weighted', 'all', undefined, seeded(9));
    const c2: Record<string, number> = {};
    for (let i = 0; i < 60_000; i++) {
      const k = q.next(true)!.key;
      c2[k] = (c2[k] ?? 0) + 1;
    }
    const avgNormal = (60_000 - c2.heavy) / 200;
    expect(c2.heavy / avgNormal).toBeGreaterThan(4.5);
    expect(c2.heavy / avgNormal).toBeLessThan(5.5);
  });

  it('nothing to play when every weight is 0', () => {
    const p = new Playlist([mk('x', 0, 1, 0)], 'weighted');
    expect(p.current()).toBeNull();
    expect(weightedPick([0, 0], Math.random)).toBe(-1);
  });

  it('a single playable item keeps playing', () => {
    const p = new Playlist([mk('x', 0, 1, 3), mk('y', 0, 1, 0)], 'weighted');
    expect(p.current()!.key).toBe('x');
    expect(p.next(true)!.key).toBe('x');
  });
});

describe('peek', () => {
  it('shows the next items in order, wrapping with repeat all', () => {
    const p = new Playlist(items, 'nameAsc', 'all', 'a10.jpg');
    expect(p.peek(2).map((x) => x.key)).toEqual(['b2.jpg', 'a2.jpg']);
    const off = new Playlist(items, 'nameAsc', 'off', 'a10.jpg');
    expect(off.peek(5).map((x) => x.key)).toEqual(['b2.jpg']);
  });

  it('in random order, chooses the next ones now and then goes to them', () => {
    const p = new Playlist(items, 'random');
    const ahead = p.peek(2).map((x) => x.key);
    expect(ahead).toHaveLength(2);
    // Asking again gives the same ones (they are kept), and Next goes to them in turn.
    expect(p.peek(2).map((x) => x.key)).toEqual(ahead);
    expect(p.next()?.key).toBe(ahead[0]);
    expect(p.next()?.key).toBe(ahead[1]);
  });
});

describe('peekBack', () => {
  it('shows the items before, nearest first, wrapping with repeat all', () => {
    const p = new Playlist(items, 'nameAsc', 'all', 'a10.jpg');
    expect(p.peekBack(2).map((x) => x.key)).toEqual(['a2.jpg', 'b2.jpg']);
    const off = new Playlist(items, 'nameAsc', 'off', 'a10.jpg');
    expect(off.peekBack(5).map((x) => x.key)).toEqual(['a2.jpg']);
    expect(off.peekBack(1)[0].key).toBe(off.prev()!.key);
  });

  it('in random modes, what was shown before', () => {
    const p = new Playlist(items, 'random', 'all', 'a2.jpg', seeded(3));
    expect(p.peekBack(1)).toEqual([]);
    const second = p.next()!.key;
    p.next();
    expect(p.peekBack(2).map((x) => x.key)).toEqual([second, 'a2.jpg']);
    expect(p.prev()!.key).toBe(second);
  });
});

describe('date sorts use the picture date; Recently added uses when it was added', () => {
  it('orders by date taken, and by date added for "added"', () => {
    const e = (key: string, added: number, date: number) => ({ key, name: key, added, date, size: 1 });
    const list = [e('a', 100, 5), e('b', 100, 9), e('c', 200, 1)];
    expect(sorted(list, 'newest').map((x) => x.key)).toEqual(['b', 'a', 'c']);
    expect(sorted(list, 'oldest').map((x) => x.key)).toEqual(['c', 'a', 'b']);
    expect(sorted(list, 'added').map((x) => x.key)).toEqual(['c', 'a', 'b']);
  });
});

describe('first', () => {
  it('goes back to the start of the order (a resumed slideshow starting over)', () => {
    const p = new Playlist(items, 'nameAsc', 'all', 'b2.jpg');
    expect(p.current()?.name).toBe('b2.jpg');
    expect(p.first()?.name).toBe('a2.jpg');
    expect(p.next()?.name).toBe('a10.jpg');
    expect(p.prev()?.name).toBe('a2.jpg');
  });
});

describe('taking an item out, and putting it back (delete and undo in the viewer)', () => {
  const many = Array.from({ length: 10 }, (_, i) => mk(`f${i}`, i));
  const round = (p: Playlist, n: number) => Array.from({ length: n }, () => p.next()!.key);

  it('a shuffle goes on with its round: nothing seen comes again, Previous still works', () => {
    const p = new Playlist(many, 'shuffle', 'all', undefined, seeded(7));
    const seen = [p.current()!.key, ...round(p, 5)];
    const gone = seen[5];
    const next = p.peek(1)[0].key;
    expect(p.remove(gone)!.key).toBe(next);
    expect(p.length).toBe(9);
    expect(p.index()).toBe(5);
    // What is left of the round: the ones not seen yet, each once.
    const rest = [p.current()!.key, ...round(p, 3)];
    expect(new Set([...seen, ...rest]).size).toBe(10);
    // And the next round doesn't bring the deleted one back.
    expect(round(p, 9)).not.toContain(gone);
  });

  it('Previous goes back to what was shown before the deleted one', () => {
    for (const order of ['shuffle', 'random', 'weighted'] as const) {
      const p = new Playlist(many, order, 'off', undefined, seeded(3));
      const a = p.current()!.key;
      const b = p.next()!.key;
      p.remove(b);
      expect(p.current()!.key).not.toBe(b);
      expect(p.prev()!.key, order).toBe(a);
    }
  });

  it('undo shows it again, and the one shown meanwhile comes next', () => {
    for (const order of ['shuffle', 'random', 'weighted', 'nameAsc'] as const) {
      const p = new Playlist(many, order, 'all', undefined, seeded(5));
      p.next();
      const gone = p.current()!.key;
      const back = p.peekBack(1)[0].key;
      const then = p.remove(gone)!.key;
      expect(p.insert(gone, many)!.key, order).toBe(gone);
      expect(p.length).toBe(10);
      expect(p.next()!.key, order).toBe(then);
      p.prev();
      if (order === 'shuffle' || order === 'nameAsc') expect(p.prev()!.key, order).toBe(back);
    }
  });

  it('at the end, the one before shows; the last one leaves nothing', () => {
    const p = new Playlist(items, 'nameAsc', 'all', 'b2.jpg');
    expect(p.remove('b2.jpg')!.key).toBe('a10.jpg');
    p.remove('a10.jpg');
    p.remove('a2.jpg');
    expect(p.current()).toBeNull();
    expect(p.next()).toBeNull();
  });

  it('one that is not showing leaves the one on screen alone', () => {
    const p = new Playlist(items, 'nameAsc', 'all', 'b2.jpg');
    expect(p.remove('a2.jpg')!.key).toBe('b2.jpg');
    expect(p.index()).toBe(1);
    const r = new Playlist(many, 'random', 'all', 'f5', seeded(3));
    const ahead = r.peek(3).map((x) => x.key);
    const out = many.find((x) => x.key !== 'f5' && !ahead.includes(x.key))!.key;
    expect(r.remove(out)!.key).toBe('f5');
    expect(r.peek(3).map((x) => x.key)).toEqual(ahead);
  });

  it('weight 0 for everything left: nothing more to play, no endless search', () => {
    const p = new Playlist([mk('a', 0, 1, 1), mk('b', 0, 1, 0)], 'weighted');
    expect(p.remove('a')).toBeNull();
  });
});

describe('the ends', () => {
  it('with repeat off, Next at the end and Previous at the start do nothing', () => {
    const p = new Playlist(items, 'nameAsc', 'off', 'b2.jpg');
    expect(p.next()).toBeNull();
    expect(p.current()?.key).toBe('b2.jpg');
    const q = new Playlist(items, 'nameAsc', 'off');
    expect(q.prev()).toBeNull();
    expect(q.current()?.key).toBe('a2.jpg');
    const r = new Playlist(items, 'random', 'all', 'a2.jpg');
    expect(r.prev()).toBeNull();
    expect(r.current()?.key).toBe('a2.jpg');
  });
});

describe('upcoming', () => {
  it('in order: from the next one on', () => {
    expect(new Playlist(items, 'nameAsc', 'all', 'a10.jpg').upcoming().map((x) => x.key)).toEqual(['b2.jpg', 'a2.jpg']);
  });

  it('weighted random: the whole list at once, without choosing it ahead', () => {
    let asked = 0;
    const list = Array.from({ length: 20_000 }, (_, i) => mk(`n${i}`, i));
    const p = new Playlist(list, 'weighted', 'all', 'n0', () => (asked++, 0.5));
    expect(p.upcoming()).toHaveLength(20_000);
    expect(asked).toBe(0);
  });
});
