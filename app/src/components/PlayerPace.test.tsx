/* eslint-disable */
// A slideshow keeps its pace on pictures that were decoded ahead (the real Player, in a pretend page).
import { it, expect, vi } from 'vitest';
import { makePage, page } from '../testing/fakepage';
vi.setConfig({ testTimeout: 60_000 });
makePage();
const g: any = globalThis;
Object.getPrototypeOf(page.doc.createElement('div')).replaceChildren = function () { for (const c of [...this.childNodes]) c.remove(); };
class IB { constructor(public width: number, public height: number) {} close() { this.width = 0; this.height = 0; } }
g.ImageBitmap = IB;
g.createImageBitmap = async (_b: any, o: any) => { await new Promise((r) => setTimeout(r, 5)); return o?.resizeWidth ? new IB(o.resizeWidth, Math.round(o.resizeWidth * 0.75)) : new IB(4000, 3000); };
g.fetch = async () => ({ ok: true, arrayBuffer: async () => new ArrayBuffer(16) });
g.Worker = class { constructor() { throw new Error('none'); } };
g.matchMedia = () => ({ matches: false, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} });
const { createRoot } = await import('react-dom/client');
const { mock } = await import('../apimock');
const base = mock.call;
mock.call = async (cmd: string, a: any) => { try { return await (base as any)(cmd, a); } catch { return null as any; } };
const { setPrefsConfig } = await import('../prefs');
setPrefsConfig(structuredClone(mock.state).config as any);
const { Player } = await import('./Player');
const { DEFAULT_PLAYBACK } = await import('../presets');
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

it('slideshow keeps its pace on pictures decoded ahead', async () => {
  const items = Array.from({ length: 6 }, (_, i) => ({ key: `v${i + 1}`, itemId: i + 1, name: `p${i + 1}.jpg`, kind: 'image', src: `vault://media/${i + 1}`, width: 4000, height: 3000, added: i, size: 1, weight: 1, favourite: false, folderId: 1 })) as any[];
  const at: [string, number][] = [];
  const t0 = performance.now();
  const host = page.doc.body.appendChild(page.doc.createElement('div'));
  const ref: any = { current: null };
  const root = createRoot(host);
  root.render(<Player ref={ref} items={items} settings={{ ...DEFAULT_PLAYBACK, imageSeconds: 0.4, transition: 'none' as any }} onSettings={() => {}} autoSlideshow keys activityId="t"
    onCurrent={(x: any) => { if (x) at.push([x.key, Math.round(performance.now() - t0)]); }} />);
  await sleep(6000);
  root.unmount();
  expect(at.length).toBeGreaterThan(5);
});
