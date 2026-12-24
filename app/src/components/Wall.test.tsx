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

it('a small piece plays the preview clip, a big one, one with sound or one whose clip is too small the video itself', async () => {
  const { WallVideo, GridMedia } = await import('./gridmedia');
  const film = { ...pic(1), kind: 'video', thumb: 't/1', src: 'm/1', tiny: 'tiny/1', width: 3840, height: 2160 };
  const at = page.doc.body.appendChild(page.doc.createElement('div'));
  const show = async (el: any) => {
    root?.unmount();
    root = createRoot(at);
    root.render(el);
    await sleep(40);
    return page.doc.querySelector('video');
  };
  expect((await show(<WallVideo item={film} box={{ w: 640, h: 360 }} stopped />)).src).toBe('tiny/1');
  expect((await show(<WallVideo item={film} box={{ w: 640, h: 360 }} stopped clip={false} />)).src).toBe('m/1');
  expect((await show(<WallVideo item={film} box={{ w: 1600, h: 900 }} stopped />)).src).toBe('m/1');
  // An old, small clip: found out once it is loaded.
  const v = await show(<WallVideo item={film} box={{ w: 640, h: 360 }} stopped />);
  Object.assign(v, { videoWidth: 426, videoHeight: 240, duration: 6 });
  v.dispatchEvent(event('loadedmetadata', { bubbles: false }));
  await sleep(40);
  expect(page.doc.querySelector('video').src).toBe('m/1');
  // A clip that is gone.
  (await show(<WallVideo item={film} box={{ w: 640, h: 360 }} stopped />)).dispatchEvent(event('error', { bubbles: false }));
  await sleep(40);
  expect(page.doc.querySelector('video').src).toBe('m/1');
  // GIFs: the clip where there is one, else the GIF.
  const gif = { ...film, kind: 'gif' };
  expect((await show(<GridMedia item={gif} box={{ w: 300, h: 300 }} play={false} stopped={false} />)).src).toBe('tiny/1');
  expect(await show(<GridMedia item={{ ...gif, tiny: null }} box={{ w: 300, h: 300 }} play={false} stopped={false} />)).toBeNull();
  expect(page.doc.querySelector('img').src).toBe('m/1');
});

it('only so many GIFs play at once; one that goes gives its place back', async () => {
  const { GridMedia, MAX_WALL_GIFS } = await import('./gridmedia');
  const gifs = Array.from({ length: MAX_WALL_GIFS + 6 }, (_, i) => ({ ...pic(i + 1), kind: 'gif', thumb: `t/${i + 1}`, tiny: `tiny/${i + 1}` }));
  root = createRoot(page.doc.body.appendChild(page.doc.createElement('div')));
  const show = async (list: any[]) => {
    root.render(<>{list.map((g) => <GridMedia key={g.key} item={g} box={{ w: 200, h: 200 }} play={false} stopped={false} />)}</>);
    await sleep(60);
    return page.doc.querySelectorAll('video').length;
  };
  expect(await show(gifs)).toBe(MAX_WALL_GIFS);
  expect(await show(gifs.slice(10, MAX_WALL_GIFS))).toBe(MAX_WALL_GIFS - 10);
  expect(await show([...gifs.slice(10, MAX_WALL_GIFS), ...gifs.slice(MAX_WALL_GIFS)])).toBe(MAX_WALL_GIFS - 4);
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
