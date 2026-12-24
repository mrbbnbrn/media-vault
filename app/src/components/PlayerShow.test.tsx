/* eslint-disable @typescript-eslint/no-explicit-any */
// What the real Player does around a running slideshow (in a pretend page): questions stay with the item
// they were opened for, what has ended doesn't play, F right after a change means the item before.
import { afterEach, expect, it, vi } from 'vitest';
import { event, makePage, page } from '../testing/fakepage';

vi.setConfig({ testTimeout: 60_000 });
makePage();
const g: any = globalThis;
Object.getPrototypeOf(page.doc.createElement('div')).replaceChildren = function () { for (const c of [...this.childNodes]) c.remove(); };
class Bitmap { constructor(public width: number, public height: number) {} close() {} }
g.ImageBitmap = Bitmap;
g.createImageBitmap = async (_: unknown, o: any) => new Bitmap(o?.resizeWidth ?? 400, 300);
g.fetch = async () => ({ ok: true, arrayBuffer: async () => new ArrayBuffer(16) });
g.Worker = class { constructor() { throw new Error('none'); } };
g.HTMLInputElement = class {};
g.reportError = (e: unknown) => console.error('REPORTED', e);
await import('../keyguard');
const { createRoot } = await import('react-dom/client');
const { mock } = await import('../apimock');
const log: [string, any][] = [];
mock.call = (async (cmd: string, a: any) => {
  log.push([cmd, a]);
  return /faces|bookmarks/.test(cmd) ? [] : null;
}) as typeof mock.call;
const { setPrefsConfig } = await import('../prefs');
setPrefsConfig(structuredClone(mock.state).config as any);
const { Player } = await import('./Player');
const { DEFAULT_PLAYBACK } = await import('../presets');
const { anythingPlaying } = await import('../activity');
const { watching } = await import('../bgpace');
const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));
async function until(what: () => unknown) {
  for (const end = Date.now() + 15_000; !what();) {
    if (Date.now() > end) throw new Error('never happened');
    await sleep(3);
  }
}

const one = (id: number, more: any = {}) => ({ key: `v${id}`, itemId: id, name: `p${id}.jpg`, kind: 'image', src: `vault://media/${id}`, width: 400, height: 300, added: id, size: 1, weight: 1, favourite: false, folderId: 1, thumb: null, durationMs: null, ...more });
let root: any = null;
const ref: any = { current: null };
let shown: string[] = [];
let hearts: [number, boolean][] = [];
function show(items: any[], settings: any = {}, more: any = {}) {
  shown = [];
  hearts = [];
  log.length = 0;
  const host = page.doc.body.appendChild(page.doc.createElement('div'));
  root = createRoot(host);
  root.render(<Player ref={ref} items={items} settings={{ ...DEFAULT_PLAYBACK, transition: 'none', ...settings }} onSettings={() => {}} autoSlideshow keys activityId="t"
    onCurrent={(x: any) => { if (x) shown.push(x.key); }} onFavourite={(x: any, on: boolean) => { hearts.push([x.itemId, on]); }} {...more} />);
}
afterEach(async () => {
  root?.unmount();
  root = null;
  await sleep(20);
  page.doc.body.childNodes.slice().forEach((c: any) => c.remove());
});
const button = (text: string) => page.doc.querySelectorAll('button').find((b: any) => b.textContent.includes(text));
const key = (k: string) => page.doc.body.dispatchEvent(event('keydown', { key: k }));

it('a question stays with the item it was opened for, and the slideshow waits for it', async () => {
  show([1, 2, 3, 4].map((i) => one(i)), { imageSeconds: 0.5 });
  await until(() => shown.length === 2);
  page.doc.querySelector('.stage').dispatchEvent(event('contextmenu', { clientX: 5, clientY: 5 }));
  await until(() => button('Reset faces and scan again'));
  await sleep(900);
  expect(shown.length).toBe(2); // (the menu alone holds it too)
  button('Reset faces and scan again').click();
  await until(() => button('Reset and scan'));
  await sleep(900);
  expect(shown.length).toBe(2);
  button('Reset and scan').click();
  await until(() => log.some(([c]) => c === 'faces_reset'));
  expect(log.find(([c]) => c === 'faces_reset')![1].media).toEqual([2]);
  await until(() => shown.length > 2); // on it goes
});

it('a video that has ended does not play any more, and one press plays it again', async () => {
  show([one(1, { kind: 'video', name: 'a.mp4' }), one(2)], {}, { autoSlideshow: false });
  await until(() => page.doc.querySelector('video.media'));
  await sleep(20);
  expect(anythingPlaying()).toBe(true);
  const v = page.doc.querySelector('video.media');
  let plays = 0;
  v.ended = true;
  v.play = () => { plays += 1; return Promise.resolve(); };
  v.dispatchEvent(event('ended', { bubbles: false }));
  await until(() => !anythingPlaying());
  expect([ref.current.isPaused(), plays]).toEqual([true, 0]);
  key(' ');
  await until(() => anythingPlaying() && plays);
  expect(ref.current.isPaused()).toBe(false);
});

it('a slideshow counts as something moving while it runs, on every way out', async () => {
  expect(watching()).toBe(false);
  show([1, 2, 3].map((i) => one(i)), { imageSeconds: 30 });
  await until(() => watching());
  ref.current.setPaused(true);
  await until(() => !watching());
  ref.current.setPaused(false);
  await until(() => watching());
  // The window can't be seen: nothing to step aside for.
  page.doc.visibilityState = 'hidden';
  page.doc.dispatchEvent(event('visibilitychange', {}));
  await until(() => !watching());
  page.doc.visibilityState = 'visible';
  page.doc.dispatchEvent(event('visibilitychange', {}));
  await until(() => watching());
  root.unmount(); // closed, or the vault locked
  await sleep(20);
  expect(watching()).toBe(false);
  // Just looking at a picture that stands still isn't.
  show([one(1), one(2)], {}, { autoSlideshow: false });
  await until(() => shown.length === 1);
  await sleep(60);
  expect(watching()).toBe(false);
});

it('a slideshow that ends on a video stands still', async () => {
  show([one(1, { kind: 'video', name: 'a.mp4' })], { repeat: 'off' });
  await until(() => page.doc.querySelector('video.media'));
  const v = page.doc.querySelector('video.media');
  v.ended = true;
  v.dispatchEvent(event('ended', { bubbles: false }));
  await until(() => !anythingPlaying());
  expect(ref.current.isPaused()).toBe(true);
});

it('a song counts as playing, a file that cannot be shown does not', async () => {
  show([one(1, { kind: 'audio', name: 'a.mp3' })], {}, { autoSlideshow: false });
  await sleep(60);
  expect(anythingPlaying()).toBe(true);
  root.unmount();
  await sleep(20);
  show([one(1, { kind: 'video', name: 'a.mov' })], {}, { autoSlideshow: false });
  await sleep(60);
  expect(anythingPlaying()).toBe(false);
});

it('F just after the slideshow moved on means the item before; later, or when browsing by hand, the one on screen', async () => {
  show([1, 2, 3, 4, 5].map((i) => one(i)), { imageSeconds: 1.5 });
  await until(() => shown.length === 2);
  key('f');
  await sleep(5);
  expect(hearts).toEqual([[1, true]]);
  await until(() => page.doc.querySelector('.p-flash')?.textContent.includes('“p1.jpg”'));
  await sleep(700);
  key('f');
  await sleep(5);
  expect(hearts.slice(1)).toEqual([[2, true]]);
  ref.current.next();
  await until(() => shown.length === 3);
  key('f');
  await sleep(5);
  expect(hearts.slice(2)).toEqual([[3, true]]);
});

it('Delete just after the slideshow moved on takes the item before, once, and what shows stays', async () => {
  show([1, 2, 3, 4].map((i) => one(i)), { imageSeconds: 1.5 });
  mockCopies();
  await until(() => shown.length === 2);
  key('Delete');
  key('Delete');
  await sleep(100);
  expect(log.filter(([c]) => c === 'delete_items').map(([, a]) => a.ids)).toEqual([[1]]);
  expect(shown).toEqual(['v1', 'v2']);
});
function mockCopies() {
  const was = mock.call;
  mock.call = (async (cmd: string, a: any) => (cmd === 'free_copies_of' ? [] : was(cmd as never, a))) as typeof mock.call;
}

it('a slideshow leaves out the originals the window cannot show', async () => {
  show([one(1, { name: 'a.heic' }), one(2, { name: 'b.jpg' }), one(3, { name: 'c.mov', kind: 'video' }), one(4, { name: 'd.jpg' })], { imageSeconds: 0.15 });
  await until(() => shown.length >= 4);
  expect(new Set(shown)).toEqual(new Set(['v2', 'v4']));
});

it('a transition never takes longer than a third of a short stay', async () => {
  const { transitionMs } = await import('../transitions');
  const { stayMs } = await import('../presets');
  expect(transitionMs(350, null, 1, 100)).toBeCloseTo(35);
  expect(transitionMs(350, null, 1, 6000)).toBe(350);
  const s = { ...DEFAULT_PLAYBACK, imageSeconds: 0.2, videoMaxSeconds: 0 };
  expect([stayMs(s, { kind: 'image' }), stayMs(s, { kind: 'video' }), stayMs({ ...s, videoMaxSeconds: 1 }, { kind: 'video' })]).toEqual([200, null, 1000]);
});
