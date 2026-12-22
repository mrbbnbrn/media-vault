// While something plays in front the screen stays on, and is let go on pause, when hidden and on lock.
import { afterEach, expect, it, vi } from 'vitest';

const rest = vi.hoisted(() => ({ now: false, tell: () => {} }));
vi.mock('./api', () => ({ api: { reportActivity: async () => {} } }));
vi.mock('./previewgate', () => ({ isWindowResting: () => rest.now, onWindowResting: (f: () => void) => { rest.tell = f; return () => {}; } }));
let held = 0;
let refuse = false;
Object.defineProperty(globalThis, 'navigator', { configurable: true, value: { wakeLock: { request: async () => {
  if (refuse) throw new Error('battery');
  held += 1;
  let on = true;
  return { addEventListener() {}, release: async () => { if (on) held -= 1; on = false; } };
} } } });
const { anythingPlaying, setPlaying, stopAllPlaying } = await import('./activity');
const tick = () => new Promise((r) => setTimeout(r, 5));
afterEach(async () => {
  vi.useRealTimers();
  stopAllPlaying();
  rest.now = refuse = false;
  await tick();
});

it('the screen stays on while something plays, once', async () => {
  setPlaying('a', true);
  setPlaying('b', true);
  await tick();
  expect(held).toBe(1);
  setPlaying('a', false);
  await tick();
  expect(held).toBe(1);
  setPlaying('b', false);
  await tick();
  expect(held).toBe(0);
});

it('paused again before the answer came: nothing is held', async () => {
  setPlaying('a', true);
  setPlaying('a', false);
  await tick();
  expect(held).toBe(0);
});

it('let go while the window is hidden and on lock; a song needs no screen', async () => {
  setPlaying('song', true, false);
  await tick();
  expect([held, anythingPlaying()]).toEqual([0, true]);
  setPlaying('a', true);
  await tick();
  rest.now = true;
  rest.tell();
  await tick();
  expect(held).toBe(0);
  rest.now = false;
  rest.tell();
  await tick();
  expect(held).toBe(1);
  stopAllPlaying();
  await tick();
  expect([held, anythingPlaying()]).toEqual([0, false]);
});

it('refused: asked again a little later', async () => {
  vi.useFakeTimers();
  refuse = true;
  setPlaying('a', true);
  await vi.advanceTimersByTimeAsync(10);
  expect(held).toBe(0);
  refuse = false;
  await vi.advanceTimersByTimeAsync(10_000);
  expect(held).toBe(1);
});
