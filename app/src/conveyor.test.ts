import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { Conveyor } from './conveyor';
import { KEEP_MS, OneShared } from './onesurface';

describe('work handed on (conveyor)', () => {
  const later = <T,>(v: T, ms: number) => new Promise<T>((r) => setTimeout(() => r(v), ms));
  it('deals with the results in the order they were handed on, one at a time', async () => {
    const got: number[] = [];
    let at = 0;
    const c = new Conveyor<number>(async (n) => {
      at++;
      expect(at).toBe(1);
      await later(0, 1);
      got.push(n);
      at--;
    });
    c.add(later(1, 20));
    c.add(later(2, 1));
    c.add(later(3, 5));
    expect(c.waiting).toBe(3);
    await c.room(1);
    expect(got).toEqual([1, 2]);
    await c.drained();
    expect(got).toEqual([1, 2, 3]);
  });
  it('the first failure stops the rest and comes out when asked', async () => {
    const got: number[] = [];
    const c = new Conveyor<number>((n) => void got.push(n));
    c.add(Promise.resolve(1));
    c.add(Promise.reject(new Error('broken')));
    c.add(Promise.resolve(3));
    await expect(c.drained()).rejects.toThrow('broken');
    await expect(c.room(5)).rejects.toThrow('broken');
    await later(0, 5);
    expect(got).toEqual([1]);
  });
  it('waiting for room ends when told to stop', async () => {
    const c = new Conveyor<number>(() => {});
    let stop = false;
    c.add(later(1, 5));
    c.add(new Promise(() => {})); // never ends
    setTimeout(() => (stop = true), 1);
    await c.room(0, () => stop);
    expect(c.waiting).toBeGreaterThan(0);
  });
});

describe('the shared drawing surface', () => {
  beforeEach(() => void vi.useFakeTimers());
  afterEach(() => void vi.useRealTimers());
  const ok = () => true;
  it('is kept between pictures and let go a minute after the last one', () => {
    const freed: string[] = [];
    const s = new OneShared<string>((t) => void freed.push(t));
    expect(s.take(ok)).toBeNull();
    s.put('a');
    expect(s.taken).toBe(true);
    expect(s.take(ok)).toBeNull(); // in use: a second picture gets its own
    s.giveBack('a');
    vi.advanceTimersByTime(KEEP_MS - 1);
    expect(s.take(ok)).toBe('a');
    // In use for longer than a minute: stays.
    vi.advanceTimersByTime(KEEP_MS * 3);
    expect(freed).toEqual([]);
    s.giveBack('a');
    vi.advanceTimersByTime(KEEP_MS);
    expect(freed).toEqual(['a']);
    expect(s.take(ok)).toBeNull();
  });
  it('goes at once on lock, or as soon as the picture using it is gone', () => {
    const freed: string[] = [];
    const s = new OneShared<string>((t) => void freed.push(t));
    s.put('a');
    s.giveBack('a');
    s.drop();
    expect(freed).toEqual(['a']);
    s.put('b');
    s.drop();
    expect(freed).toEqual(['a']);
    s.giveBack('b');
    expect(freed).toEqual(['a', 'b']);
    vi.advanceTimersByTime(KEEP_MS * 2);
    expect(freed).toEqual(['a', 'b']);
  });
  it('one the graphics card took back is replaced, not used or freed again', () => {
    const freed: string[] = [];
    const s = new OneShared<string>((t) => void freed.push(t));
    s.put('a');
    s.lost('a');
    s.giveBack('a');
    vi.advanceTimersByTime(KEEP_MS * 2);
    expect(freed).toEqual([]);
    expect(s.taken).toBe(false);
  });
});
