/* eslint-disable @typescript-eslint/no-explicit-any */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ctrlWheel } from './ctrlwheel';

/** An element (or the window) that remembers its listeners and whether each may stop the turn. */
class Place {
  list: { type: string; fn: (e: any) => void; passive: boolean }[] = [];
  addEventListener(type: string, fn: any, o?: any) {
    if (!this.list.some((l) => l.type === type && l.fn === fn)) this.list.push({ type, fn, passive: o?.passive === true });
  }
  removeEventListener(type: string, fn: any) {
    this.list = this.list.filter((l) => l.type !== type || l.fn !== fn);
  }
  send(type: string, o: any = {}) {
    let stopped = false;
    for (const l of [...this.list]) if (l.type === type) l.fn({ type, ctrlKey: false, key: '', deltaY: 0, ...o, preventDefault: () => { stopped ||= !l.passive; } });
    return stopped;
  }
  blocking = () => this.list.filter((l) => l.type === 'wheel' && !l.passive).length;
}

let el: Place;
let win: Place;
let steps: number[];
let off: () => void;
beforeEach(() => {
  vi.useFakeTimers();
  el = new Place();
  win = new Place();
  steps = [];
  vi.stubGlobal('window', win);
  off = ctrlWheel(el as any, (by) => steps.push(by));
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe('Ctrl + wheel over the grid', () => {
  it('plain scrolling never waits for the window', () => {
    expect(el.blocking()).toBe(0);
    el.send('wheel', { deltaY: 100 });
    expect([el.blocking(), steps]).toEqual([0, []]);
  });
  it('with Ctrl held it steps and stops the page’s own zoom; let go, it is out of the way again', () => {
    win.send('keydown', { key: 'Control', ctrlKey: true });
    expect(el.blocking()).toBe(1);
    expect(el.send('wheel', { deltaY: 100, ctrlKey: true })).toBe(true);
    expect(el.send('wheel', { deltaY: -100, ctrlKey: true })).toBe(true);
    expect(steps).toEqual([1, -1]);
    win.send('keyup', { key: 'Control' });
    expect(el.blocking()).toBe(0);
  });
  it('a pinch on the touchpad (no key) steps too, in small bits, and is guarded while it lasts', () => {
    for (let i = 0; i < 5; i++) el.send('wheel', { deltaY: 9, ctrlKey: true });
    expect([steps, el.blocking()]).toEqual([[1], 1]);
    vi.advanceTimersByTime(600);
    expect(el.blocking()).toBe(0);
  });
  it('Ctrl let go in another window doesn’t stay down', () => {
    win.send('keydown', { key: 'Control', ctrlKey: true });
    win.send('blur');
    expect(el.blocking()).toBe(0);
    // Pressed there and still down here: any key tells.
    win.send('keydown', { key: 'a', ctrlKey: true });
    expect(el.blocking()).toBe(1);
  });
  it('leaves nothing behind', () => {
    win.send('keydown', { key: 'Control', ctrlKey: true });
    el.send('wheel', { deltaY: 9, ctrlKey: true });
    off();
    vi.advanceTimersByTime(600);
    expect([el.list.length, win.list.length]).toEqual([0, 0]);
  });
});
