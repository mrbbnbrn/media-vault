import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const told = vi.hoisted(() => [] as unknown[]);
vi.mock('./api', () => ({ inTauri: true, api: { setUserBusy: (u: unknown) => (told.push(u), Promise.resolve()) } }));

import { giveWay, PREVIEWS_WATCHED_MS, setBackgroundPaused, setPreviewsPlaying, setShowing, setVideoPlaying, tellBackendAgain, using, watching, whileNobodyWatches } from './bgpace';
import { holdCalm, noteInputForTest, resetCalm } from './calm';

beforeEach(() => {
  vi.useFakeTimers();
  resetCalm();
  told.length = 0;
});
afterEach(() => {
  vi.runOnlyPendingTimers(); // (nothing waits to be told into the next test)
  resetCalm();
  vi.useRealTimers();
});

describe('background work steps aside', () => {
  it('tells the backend each reason on its own, once', () => {
    setVideoPlaying(true);
    vi.advanceTimersByTime(300);
    expect(told).toEqual([{ busy: false, video: true, paused: false, showing: false, previews: false }]);
    setShowing(true); // the river opens over the video…
    setVideoPlaying(false);
    vi.advanceTimersByTime(300);
    expect(told.at(-1)).toEqual({ busy: false, video: false, paused: false, showing: true, previews: false });
    const n = told.length;
    setShowing(true); // …and the museum too
    setShowing(false);
    vi.advanceTimersByTime(300);
    expect(told).toHaveLength(n);
    setShowing(false);
    setBackgroundPaused(true);
    vi.advanceTimersByTime(300);
    expect(told.at(-1)).toEqual({ busy: false, video: false, paused: true, showing: false, previews: false });
    // A vault was opened: said again although nothing changed.
    tellBackendAgain();
    vi.advanceTimersByTime(300);
    expect(told.at(-1)).toEqual(told.at(-2));
    setBackgroundPaused(false);
    expect(using().paused).toBe(false);
  });

  it('previews in the grid count as watched until the window is left alone for long', async () => {
    noteInputForTest();
    setPreviewsPlaying(true);
    await vi.advanceTimersByTimeAsync(3000);
    expect(told.at(-1)).toMatchObject({ video: false, showing: false, previews: true });
    let free = false;
    void whileNobodyWatches().then(() => (free = true));
    await vi.advanceTimersByTimeAsync(5000);
    expect([watching(), free]).toEqual([true, false]);
    await vi.advanceTimersByTimeAsync(PREVIEWS_WATCHED_MS + 60_000);
    expect([watching(), free]).toEqual([false, true]);
    expect(told.at(-1)).toMatchObject({ previews: false });
    noteInputForTest();
    expect(watching()).toBe(true);
    setPreviewsPlaying(false);
    expect(watching()).toBe(false);
  });

  it('what you asked for goes on after a second of your hands; the rest waits', async () => {
    holdCalm('menu', true); // the window is in use
    let quiet = false;
    let asked = false;
    void giveWay().then(() => (quiet = true));
    void giveWay(() => false, true).then(() => (asked = true));
    await vi.advanceTimersByTimeAsync(800);
    expect([asked, quiet]).toEqual([false, false]);
    await vi.advanceTimersByTimeAsync(800);
    expect([asked, quiet]).toEqual([true, false]);
    holdCalm('menu', false);
    await vi.advanceTimersByTimeAsync(3000);
    expect(quiet).toBe(true);
  });

  it('"Pause background work" holds what you asked for too', async () => {
    setBackgroundPaused(true);
    let asked = false;
    void giveWay(() => false, true).then(() => (asked = true));
    await vi.advanceTimersByTimeAsync(5000);
    expect(asked).toBe(false);
    setBackgroundPaused(false);
    await vi.advanceTimersByTimeAsync(500);
    expect(asked).toBe(true);
  });
});
