/* eslint-disable @typescript-eslint/no-explicit-any */
// The loudness and the beats don't draw the screen that listens again; the little meter still follows them.
import { expect, it } from 'vitest';
import { makePage, page } from '../testing/fakepage';

makePage();
const { createRoot } = await import('react-dom/client');
const { mock } = await import('../apimock');
mock.call = (async (cmd: string) => (cmd === 'beats_supported' ? true : null)) as typeof mock.call;
const { useBeatLive, useBeatSync } = await import('../beats');
const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));

it('only what shows the level is drawn again', async () => {
  let screens = 0;
  let meters = 0;
  let last = [0, 0];
  let beat: any;
  function Meter({ live }: any) {
    meters += 1;
    const l = useBeatLive(live);
    last = [l.level, l.pulse];
    return null;
  }
  function Screen() {
    screens += 1;
    beat = useBeatSync({ enabled: true, everyBeats: 1, minSeconds: 999, onAdvance: () => {} });
    return <Meter live={beat.live} />;
  }
  const root = createRoot(page.doc.body.appendChild(page.doc.createElement('div')) as any);
  root.render(<Screen />);
  await sleep(150);
  const fake = (window as any).__fakeBeat;
  fake(0.5, 0.1); // (the first beat: no longer silent, a tempo)
  await sleep(300);
  const before = [screens, meters];
  for (let i = 1; i <= 10; i++) {
    fake(0.5, i / 20);
    await sleep(10);
  }
  expect(screens).toBe(before[0]);
  expect(meters).toBeGreaterThan(before[1]);
  expect(last[1]).toBeGreaterThanOrEqual(11);
  root.unmount();
});
