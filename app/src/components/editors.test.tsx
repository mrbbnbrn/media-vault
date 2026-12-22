/* eslint-disable @typescript-eslint/no-explicit-any */
// The picture editor and the layout editor: what was left without saving is offered the next time, and Ctrl+Z works.
import { afterEach, expect, it, vi } from 'vitest';
import { event, makePage, page } from '../testing/fakepage';

vi.mock('../picturecache', () => ({ bitmapOffThread: async () => ({ width: 40, height: 30, close() {} }) }));
vi.setConfig({ testTimeout: 60_000 });
makePage();
const g: any = globalThis;
g.HTMLInputElement = class {};
g.fetch = async () => ({ ok: true, blob: async () => ({ arrayBuffer: async () => new ArrayBuffer(8) }) });
g.createImageBitmap = async () => ({ width: 400, height: 300, close() {} });
const { createRoot } = await import('react-dom/client');
const { ImageEditor } = await import('./ImageEditor');
const { LayoutEditor } = await import('./LayoutEditor');
const { backTopLayer } = await import('../keylayers');
const { forgetVault } = await import('../vaultclosed');
const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));
let root: any = null;
let closed = 0;
async function close() {
  root?.unmount();
  root = null;
  await sleep(20);
  page.doc.body.childNodes.slice().forEach((c: any) => c.remove());
}
async function draw(what: any) {
  await close();
  closed = 0;
  root = createRoot(page.doc.body.appendChild(page.doc.createElement('div')));
  root.render(what);
  await sleep(80);
}
const edit = (id = 1, more: any = {}) => draw(<ImageEditor item={{ key: `v${id}`, itemId: id, name: 'a.jpg', kind: 'image', src: `m/${id}`, width: 400, height: 300 } as any}
  onClose={() => { closed += 1; }} onMessage={() => {}} onSaveRotation={() => {}} {...more} />);
const button = (text: string) => page.doc.querySelectorAll('button').find((b: any) => b.textContent.trim() === text);
const click = async (text: string) => {
  button(text).dispatchEvent(event('click'));
  await sleep(40);
};
const key = async (k: string, o = {}) => {
  page.doc.body.dispatchEvent(event('keydown', { key: k, ...o }));
  await sleep(40);
};
const cropped = () => button('1:1').classList.contains('on');
const OFFER = 'Bring my changes back';
afterEach(async () => {
  await close();
  forgetVault();
});

it('an edit left with Esc or the back button is offered the next time, for that picture only', async () => {
  await edit();
  expect(button(OFFER)).toBeUndefined();
  await click('1:1');
  await key('Escape');
  expect(closed).toBe(1);
  await edit(2);
  expect(button(OFFER)).toBeUndefined();
  await edit();
  expect(cropped()).toBe(false); // (never put back by itself)
  await click(OFFER);
  expect([cropped(), button(OFFER)]).toEqual([true, undefined]);
  backTopLayer();
  expect(closed).toBe(1);
  await edit();
  expect(button(OFFER)).toBeTruthy();
  forgetVault();
  await edit();
  expect(button(OFFER)).toBeUndefined();
});

it('opened turned and closed again: nothing to offer', async () => {
  await edit(1, { startQuarter: 1 });
  await key('Escape');
  await edit();
  expect(button(OFFER)).toBeUndefined();
});

it('Ctrl+Z and Ctrl+Y in the picture editor, step by step', async () => {
  await edit();
  await click('1:1');
  await click('16:9');
  await key('z', { ctrlKey: true });
  expect(cropped()).toBe(true);
  await key('z', { ctrlKey: true });
  expect(button('Free').classList.contains('on')).toBe(true);
  await key('z', { ctrlKey: true }); // nothing left
  await key('y', { ctrlKey: true });
  await key('y', { ctrlKey: true });
  expect(button('16:9').classList.contains('on')).toBe(true);
  await click('Reset');
  await click('Undo');
  expect(button('16:9').classList.contains('on')).toBe(true);
});

it('boxes drawn and left without saving are offered the next time; once used, no more', async () => {
  const boxes = [{ x: 0, y: 0, w: 0.5, h: 0.5 }] as any;
  let done: any = null;
  const layout = () => draw(<LayoutEditor start={boxes} name={null} canSave onSave={async () => {}} onDone={(b) => { done = b; }} onCancel={() => { closed += 1; }} />);
  const count = () => page.doc.querySelectorAll('.le-box').length;
  await layout();
  await click('Cancel');
  await layout();
  expect(button('Bring back my last drawing')).toBeUndefined(); // (nothing was changed)
  await click('Box');
  await click('Box');
  expect(count()).toBe(3);
  backTopLayer();
  expect(closed).toBe(1);
  await layout();
  expect(count()).toBe(1);
  await click('Bring back my last drawing');
  expect(count()).toBe(3);
  await click('Done');
  expect(done.length).toBe(3);
  await layout();
  expect(button('Bring back my last drawing')).toBeUndefined();
});
