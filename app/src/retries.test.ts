import { describe, expect, it } from 'vitest';
import { passing, Retries } from './retries';

describe('second chances for thumbnails and preview clips', () => {
  it('tells a passing failure from a file that can’t be read', () => {
    expect(passing(new Error('timeout'))).toBe(true);
    expect(passing(new Error('network'))).toBe(true);
    expect(passing(new TypeError('Failed to fetch'))).toBe(true);
    expect(passing(new Error('unsupported (4)'))).toBe(false);
    expect(passing(new Error('The source image cannot be decoded.'))).toBe(false);
    expect(passing('no picture')).toBe(false);
  });
  it('tries again after a rest, longer each time, and gives up after the third', () => {
    let now = 1_000_000;
    const r = new Retries(3, 60_000, () => now);
    expect(r.resting(7)).toBe(false);
    expect(r.again(7)).toBe(true);
    expect(r.size).toBe(1);
    expect(r.resting(7)).toBe(true);
    expect(r.resting(8)).toBe(false);
    now += 60_000;
    expect(r.resting(7)).toBe(false);
    expect(r.again(7)).toBe(true);
    now += 60_000;
    expect(r.resting(7)).toBe(true);
    now += 60_000;
    expect(r.resting(7)).toBe(false);
    expect(r.again(7)).toBe(false);
    // Given up: forgotten here (the library remembers it).
    expect(r.size).toBe(0);
    expect(r.resting(7)).toBe(false);
  });
  it('a success starts the count again', () => {
    const r = new Retries(3, 0);
    r.again(1);
    r.again(1);
    r.forget(1);
    expect(r.again(1)).toBe(true);
  });
});
