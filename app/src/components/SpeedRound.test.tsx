/* eslint-disable @typescript-eslint/no-explicit-any */
// The speed round: a picture's time starts when it is there, hearts are saved the viewer's way.
import { afterEach, expect, it, vi } from 'vitest';
import { event, makePage, page } from '../testing/fakepage';

vi.setConfig({ testTimeout: 60_000 });
makePage();
const { createRoot } = await import('react-dom/client');
const { mock } = await import('../apimock');
const log: [string, any][] = [];
let fails = false;
mock.call = (async (cmd: string, a: any) => {
  log.push([cmd, a]);
  if (fails && cmd === 'set_favourite') throw 'the drive is gone';
  return null;
}) as typeof mock.call;
const { SpeedRound } = await import('./SpeedRound');
const { clearUndo, peekUndo, pushUndo } = await import('../undo');
const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));
const pic = (id: number, more: any = {}) => ({ key: `v${id}`, itemId: id, name: `p${id}.jpg`, kind: 'image', src: `vault://media/${id}`, added: id, size: 1, favourite: false, folderId: 1, thumb: null, durationMs: null, ...more });
let root: any = null;
async function open(items: any[]) {
  log.length = 0;
  const host = page.doc.body.appendChild(page.doc.createElement('div'));
  root = createRoot(host);
  root.render(<SpeedRound items={items} title="x" onClose={() => {}} />);
  await sleep(60);
}
afterEach(async () => {
  root?.unmount();
  clearUndo();
  fails = false;
  await sleep(20);
  page.doc.body.childNodes.slice().forEach((c: any) => c.remove());
});
const img = () => page.doc.querySelector('.speed-pic');
const key = async (k: string, o = {}) => {
  page.doc.body.dispatchEvent(event('keydown', { key: k, ...o }));
  await sleep(60);
};
const hearts = () => log.filter(([c]) => c === 'set_favourite').map(([, a]) => [a.ids[0], a.favourite ?? a.on]);

it('a picture stays until it has been seen: its time starts when it has loaded', async () => {
  await open([pic(1), pic(9, { name: 'a.heic' }), pic(2)]);
  await sleep(1300);
  expect(img().alt ?? img().getAttribute('alt')).toBe('p1.jpg');
  img().dispatchEvent(event('load', { bubbles: false }));
  await sleep(1300);
  expect(img().getAttribute('alt')).toBe('p2.jpg'); // (and originals it can't show are left out)
});

it('Ctrl+Z takes back the last heart of the round, never something from before it', async () => {
  let before = 0;
  pushUndo('something else', async () => { before += 1; });
  const list = [pic(1), pic(2)];
  await open(list);
  await key('f');
  await key('ArrowRight');
  await key('f');
  expect(hearts()).toEqual([[1, true], [2, true]]);
  await key('z', { ctrlKey: true });
  await key('z', { ctrlKey: true });
  await key('z', { ctrlKey: true });
  expect(hearts().slice(2)).toEqual([[2, false], [1, false]]);
  expect([before, peekUndo()?.label, list.some((i) => i.favourite)]).toEqual([0, 'something else', false]);
});

it('"Undo all" takes back every heart, and leaves none of them for Ctrl+Z', async () => {
  await open([pic(1), pic(2)]);
  await key('f');
  await key('ArrowRight');
  await key('f');
  await key('Escape');
  page.doc.querySelectorAll('button').find((b: any) => b.textContent === 'Undo all').click();
  await sleep(150);
  expect(hearts().slice(2)).toEqual([[2, false], [1, false]]);
  expect(peekUndo()).toBeNull();
});

it('a heart that could not be saved goes away again', async () => {
  fails = true;
  const list = [pic(1)];
  await open(list);
  await key('f');
  expect(list[0].favourite).toBe(false);
  expect(page.doc.querySelector('.speed-heart').classList.contains('on')).toBe(false);
  expect(peekUndo()).toBeNull();
});
