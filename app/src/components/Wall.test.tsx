/* eslint-disable @typescript-eslint/no-explicit-any */
// A wall tile whose picture can't be shown gets another one, and that file isn't picked again.
import { afterEach, expect, it, vi } from 'vitest';
import { event, makePage, page } from '../testing/fakepage';

vi.setConfig({ testTimeout: 60_000 });
makePage();
const { createRoot } = await import('react-dom/client');
const { mock } = await import('../apimock');
mock.call = (async () => null) as typeof mock.call;
const { Wall } = await import('./Wall');
const { BreathingGrid } = await import('./BreathingGrid');
const { MosaicWall } = await import('./MosaicWall');
const { ParallaxLayers } = await import('./ParallaxLayers');
const { BreatheShow } = await import('./BreatheShow');
const { DEFAULT_MOSAIC } = await import('../mosaic');
const { DEFAULT_GRID_MODES } = await import('../gridmodes');
const { DEFAULT_BREATHE } = await import('../breathe');
const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));
const pic = (id: number) => ({ key: `v${id}`, itemId: id, name: `p${id}.jpg`, kind: 'image', src: `m/${id}.`, added: id, size: 1, weight: 1, favourite: false, folderId: 1, thumb: null, durationMs: null, width: 400, height: 300 }) as any;
let root: any = null;
afterEach(async () => {
  root?.unmount();
  await sleep(20);
  page.doc.body.childNodes.slice().forEach((c: any) => c.remove());
});

it('a GIF stands still while the wall is paused, and is a plain picture while it plays', async () => {
  page.win.getComputedStyle = () => ({ objectFit: 'cover', getPropertyValue: () => '' });
  const { WallGif } = await import('./gridmedia');
  root = createRoot(page.doc.body.appendChild(page.doc.createElement('div')));
  root.render(<WallGif src="m/1" stopped={false} />);
  await sleep(40);
  const img = page.doc.querySelector('img');
  Object.assign(img, { complete: true, naturalWidth: 4000, naturalHeight: 3000 });
  expect(page.doc.querySelector('canvas')).toBeNull();
  let drawn = 0;
  const proto = Object.getPrototypeOf(page.doc.createElement('canvas'));
  const was = proto.getContext;
  proto.getContext = () => ({ drawImage: () => { drawn += 1; } });
  root.render(<WallGif src="m/1" stopped />);
  await sleep(40);
  proto.getContext = was;
  expect([drawn, img.style.visibility]).toEqual([1, 'hidden']);
  expect(page.doc.querySelector('canvas').width).toBe(1800); // (as big as it is shown, not as the file is)
  root.render(<WallGif src="m/1" stopped={false} />);
  await sleep(40);
  expect([page.doc.querySelector('canvas'), img.style.visibility]).toEqual([null, '']);
});

it.each([
  ['wall', 14, (items: any[]) => <Wall items={items} count={12} speed="calm" paused onOpen={() => {}} />],
  ['breathing grid', 18, (items: any[]) => <BreathingGrid items={items} settings={DEFAULT_GRID_MODES.breathing} paused onOpen={() => {}} />],
  ['mosaic', 60, (items: any[]) => <MosaicWall items={items} settings={DEFAULT_MOSAIC} volume={0} paused onOpen={() => {}} />],
  ['parallax', 80, (items: any[]) => <ParallaxLayers items={items} settings={DEFAULT_GRID_MODES.parallax} paused onOpen={() => {}} />],
  ['breathe', 3, (items: any[]) => <BreatheShow items={items} settings={DEFAULT_BREATHE} volume={0} paused showStatus={false} onOpen={() => {}} />],
])('%s', async (_, count, make) => {
  const items = Array.from({ length: count as number }, (_x, i) => pic(i + 1));
  root = createRoot(page.doc.body.appendChild(page.doc.createElement('div')));
  root.render(make(items));
  await sleep(120);
  const imgs = () => page.doc.querySelectorAll('img').filter((i: any) => !i.closest('.blur-backdrop'));
  const bad: string = imgs()[0].src;
  const n = imgs().length;
  for (const i of imgs()) if (i.src === bad) i.dispatchEvent(event('error', { bubbles: false }));
  await sleep(1200);
  expect(imgs().some((i: any) => i.src === bad)).toBe(false);
  expect(imgs().length).toBeGreaterThan(Math.max(0, n - 3));
});
