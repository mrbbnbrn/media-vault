/* eslint-disable @typescript-eslint/no-explicit-any */
// Reading a PDF: it opens at the page you were on, "go to page", and Space scrolls instead of starting a slideshow.
import { afterEach, expect, it, vi } from 'vitest';
import { event, makePage, page } from '../testing/fakepage';

vi.mock('../docs', async (real) => ({
  ...(await real<typeof import('../docs')>()),
  fetchBytes: async () => new Uint8Array(4),
  openPdf: async () => ({ numPages: 9, getPage: async () => ({ getViewport: () => ({ width: 100, height: 100 }) }), loadingTask: { destroy() {} } }),
  drawPage: () => ({ done: Promise.resolve(), cancel() {} }),
  forgetPage: () => {},
}));
vi.setConfig({ testTimeout: 60_000 });
makePage();
const g: any = globalThis;
g.HTMLInputElement = class {};
Object.getPrototypeOf(page.doc.createElement('div')).replaceChildren = function () { for (const c of [...this.childNodes]) c.remove(); };
// Pages of 1000 under each other, in a window of 900.
const el = Object.getPrototypeOf(page.doc.createElement('div'));
const pagesIn = (e: any) => e.querySelectorAll('.pdf-page');
el.getElementsByClassName = function (c: string) { return this.querySelectorAll(`.${c}`); };
Object.defineProperty(el, 'offsetTop', { configurable: true, get() { return pagesIn(this.parentNode).indexOf(this) * 1000 + 76; } });
Object.defineProperty(el, 'offsetHeight', { configurable: true, get() { return 1000; } });
Object.defineProperty(el, 'scrollHeight', { configurable: true, get() { return 9200; } });
const scrolled: any[] = [];
el.scrollTo = function (o: any) { scrolled.push(o); this.scrollTop = Math.max(0, Math.min(8300, o.top)); };
const { createRoot } = await import('react-dom/client');
const { mock } = await import('../apimock');
let ui: Record<string, string> = {};
mock.call = (async (cmd: string, a: any) => {
  if (cmd === 'ui_get') return ui[a.key] ?? null;
  if (cmd === 'ui_set') return void (ui[a.key] = a.value);
  return /faces|bookmarks/.test(cmd) ? [] : null;
}) as typeof mock.call;
const { setPrefsConfig } = await import('../prefs');
setPrefsConfig(structuredClone(mock.state).config as any);
const { Player } = await import('./Player');
const { DEFAULT_PLAYBACK } = await import('../presets');
const { forgetVault } = await import('../vaultclosed');
const { notePdfPage, pdfPage } = await import('../pdfpages');
const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));
let root: any = null;
const seen: string[] = [];
async function close() {
  root?.unmount();
  root = null;
  await sleep(20);
  page.doc.body.childNodes.slice().forEach((c: any) => c.remove());
}
async function open(auto = false) {
  await close();
  seen.length = scrolled.length = 0;
  root = createRoot(page.doc.body.appendChild(page.doc.createElement('div')));
  const items = [1, 2].map((id) => ({ key: `v${id}`, itemId: id, name: `d${id}.pdf`, kind: 'pdf', src: `m/${id}`, added: id, size: 1, weight: 1, favourite: false, folderId: 1, thumb: null, durationMs: null })) as any;
  root.render(<Player items={items} startKey="v1" settings={{ ...DEFAULT_PLAYBACK, imageSeconds: 0.5 }} onSettings={() => {}} autoSlideshow={auto} keys activityId="t" onCurrent={(x) => { if (x) seen.push(x.key); }} />);
  for (const end = Date.now() + 15_000; !page.doc.querySelector('.pdf-go') && Date.now() < end;) await sleep(10);
  await sleep(80);
}
afterEach(async () => {
  await close();
  forgetVault();
  ui = {};
});
const sc = () => page.doc.querySelector('.doc-scroll');
const field = () => page.doc.querySelector('.pdf-go').querySelector('input');
const key = async (k: string, o = {}) => {
  page.doc.body.dispatchEvent(event('keydown', { key: k, ...o }));
  await sleep(40);
};

it('Space and Page Down scroll, and never start the slideshow', async () => {
  await open();
  await key(' ');
  await key('PageDown');
  expect(sc().scrollTop).toBe(1400);
  await key(' ', { shiftKey: true });
  await key('PageUp');
  expect(sc().scrollTop).toBe(0);
  await key('End');
  await sleep(900);
  expect(seen).toEqual(['v1']);
});

it('while a slideshow runs, Space stops it', async () => {
  await open(true);
  await key(' ');
  const n = seen.length;
  await sleep(900);
  expect([scrolled.length, seen.length]).toEqual([0, n]);
});

it('opens at the page you were on; at its end it starts over next time', async () => {
  await open();
  expect(sc().scrollTop).toBe(0);
  field().value = '5';
  field().dispatchEvent(event('keydown', { key: 'Enter' }));
  await sleep(60);
  expect([sc().scrollTop, field().defaultValue]).toEqual([4006, '5']);
  await sleep(1700);
  forgetVault(); // locked, and opened again
  await open();
  expect(sc().scrollTop).toBe(4006);
  await key('End');
  await sleep(60);
  expect(await pdfPage(1)).toBe(1);
});

it('nothing is written after the vault closed, or before what is kept was read', async () => {
  ui.pdfPages = '[[7,3]]';
  notePdfPage(1, 4, 9);
  await sleep(1700);
  expect(ui.pdfPages).toBe('[[7,3]]');
  expect(await pdfPage(7)).toBe(3);
  notePdfPage(1, 4, 9);
  forgetVault();
  ui = {};
  await sleep(1700);
  expect(ui).toEqual({});
});
