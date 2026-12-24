// The real grid in a pretend page (testing/fakepage.ts): what plays, when it draws again.
/* eslint-disable @typescript-eslint/no-explicit-any */
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Item, Kind } from '../api';
import { event, makePage, page } from '../testing/fakepage';

vi.setConfig({ testTimeout: 30_000 });
makePage();
const React = await import('react');
const { createRoot } = await import('react-dom/client');
const { MediaGrid } = await import('./MediaGrid');
const { setPreviewCover } = await import('../previewgate');
const { using } = await import('../bgpace');
const { HOVER_SETTLE_MS } = await import('../previewplan');

const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));
const item = (id: number, kind: Kind, more: Partial<Item> = {}): Item => ({
  id, kind, name: `item ${id}`, ext: kind === 'video' ? 'mp4' : 'gif', size: 5_000_000, width: 1600, height: 1200, durationMs: 60_000, favourite: false, weight: 1,
  thumb: 'ok', thumbV: 'v', importedAt: id, folderId: null, takenAt: id, views: 0, deletedAt: null, preview: true, tiny: true, copyOf: null, linked: false,
  note: null, resumeMs: null, sketch: null, ...more,
} as Item);

let root: any = null;
let draws = 0;
let scroller: any;
async function show(items: Item[], more: Record<string, unknown> = {}) {
  scroller = page.doc.body.appendChild(page.doc.createElement('main'));
  root = createRoot(scroller);
  const props: any = {
    items, columns: 3, selected: new Set(), onSelect() {}, anchor: null, onOpen() {}, onContext() {}, preview: 'all', scroller: { current: scroller }, minimap: true, hoverInfo: true, ...more,
  };
  root.render(<React.Profiler id="grid" onRender={() => { draws += 1; }}><MediaGrid {...props} /></React.Profiler>);
  await sleep(250);
  draws = 0;
}
afterEach(async () => {
  root?.unmount();
  for (const c of [...page.doc.body.childNodes]) c.remove();
  setPreviewCover('test', false);
  await sleep(5);
});

const tile = (id: number) => page.doc.querySelector(`[data-item="${id}"]`);
/** The addresses of what plays on a tile. */
const plays = (id: number): string[] => (tile(id)?.querySelectorAll('video') ?? []).concat(tile(id)?.querySelectorAll('img.live') ?? []).map((v: any) => v.src);
const playing = () => page.doc.querySelectorAll('[data-item]').map((t: any) => Number(t.dataset.item)).filter((id: number) => plays(id).length);
const over = (id: number) => tile(id).dispatchEvent(event('pointerover'));
const out = (id: number) => tile(id).dispatchEvent(event('pointerout'));
const scrollTo = async (y: number) => {
  scroller.scrollTop = y;
  await sleep(20);
};
const videos = (n: number, more: Partial<Item> = {}) => Array.from({ length: n }, (_, i) => item(i + 1, 'video', more));

describe('what plays in the grid', () => {
  it('every tile on screen its clip; the video itself only where the mouse rests', async () => {
    await show(videos(60));
    const on = playing();
    expect(on.length).toBeGreaterThan(3);
    expect(on.length).toBeLessThan(12);
    for (const id of on) expect(plays(id)[0]).toMatch(/tiny\/\d+$/);
    // Sweeping over tiles starts nothing.
    for (const id of [1, 2, 3]) {
      over(id);
      await sleep(HOVER_SETTLE_MS / 5);
      out(id);
    }
    await sleep(HOVER_SETTLE_MS + 40);
    expect(on.flatMap(plays).filter((s: string) => s.includes('media/'))).toEqual([]);
    over(2);
    await sleep(HOVER_SETTLE_MS + 60);
    // (The clip goes on until the video shows its first picture.)
    expect(plays(2).some((s) => s.includes('media/2'))).toBe(true);
    expect(plays(2).some((s) => s.includes('tiny/2'))).toBe(true);
    expect(plays(1).some((s) => s.includes('media/'))).toBe(false);
  });

  it('clips only: also under the mouse', async () => {
    await show(videos(30), { previewQuality: 'tiny' });
    over(1);
    await sleep(HOVER_SETTLE_MS + 60);
    expect(plays(1)).toEqual([expect.stringContaining('tiny/1')]);
  });

  it('GIFs without a clip play themselves on four tiles, and on none while nobody can see them', async () => {
    await show(Array.from({ length: 30 }, (_, i) => item(i + 1, 'gif', { tiny: false, preview: false })));
    expect(playing()).toHaveLength(4);
    setPreviewCover('test', true);
    await sleep(20);
    expect(playing()).toHaveLength(0);
    setPreviewCover('test', false);
    await sleep(20);
    expect(playing()).toHaveLength(4);
  });

  it('background work is told that something plays', async () => {
    await show(videos(12));
    await sleep(150);
    page.win.dispatchEvent(event('pointermove'));
    expect(using().previews).toBe(true);
    root.unmount();
    await sleep(10);
    expect(using().previews).toBe(false);
  });
});

describe('scrolling the grid', () => {
  it('draws again only when other tiles come or go; the minimap follows by itself', async () => {
    await show(videos(300));
    const y = Number.parseFloat(tile(4).style.height);
    expect(y).toBeGreaterThan(300);
    const strip = page.doc.querySelector('.minimap');
    const at = Number(strip.getAttribute('aria-valuenow'));
    // The first small steps still settle the direction; then, well inside a row, nothing is drawn.
    await scrollTo(20);
    await sleep(400);
    draws = 0;
    for (let i = 1; i <= 10; i++) await scrollTo(20 + i * 2);
    expect(draws).toBeLessThanOrEqual(2);
    await scrollTo(y * 40);
    await sleep(400);
    expect(draws).toBeGreaterThan(0);
    expect(Number(strip.getAttribute('aria-valuenow'))).toBeGreaterThan(at);
    expect(playing().every((id: number) => id > 60)).toBe(true);
  });

  it('a tile goes on playing a little past the edge', async () => {
    await show(videos(60));
    const h = Number.parseFloat(tile(1).style.height);
    expect(plays(1)).toHaveLength(1);
    const player = tile(1).querySelector('video');
    for (let p = 0; p <= h + 100; p += 60) await scrollTo(p);
    await scrollTo(h + 100);
    await sleep(350);
    expect(tile(1).querySelector('video')).toBe(player);
    await scrollTo(h + 260);
    await sleep(350);
    expect(plays(1)).toHaveLength(0);
  });

  it('only the tile under the mouse carries its name and size', async () => {
    await show(videos(30));
    expect(page.doc.querySelectorAll('.tile-info')).toHaveLength(0);
    over(5);
    await sleep(20);
    expect(page.doc.querySelectorAll('.tile-info')).toHaveLength(1);
    expect(tile(5).querySelector('.tile-info').textContent).toContain('1600×1200');
  });
});
