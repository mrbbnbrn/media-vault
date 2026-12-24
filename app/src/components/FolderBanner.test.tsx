/* eslint-disable @typescript-eslint/no-explicit-any */
// A banner that moves rests while it can't be seen, and only goes on when it can.
import { afterEach, expect, it, vi } from 'vitest';
import { makePage, page } from '../testing/fakepage';

vi.setConfig({ testTimeout: 60_000 });
makePage();
let seen: ((on: boolean) => void) | null = null;
const was = globalThis.IntersectionObserver;
(globalThis as any).IntersectionObserver = class {
  constructor(cb: any) {
    seen = (on) => cb([{ isIntersecting: on }]);
  }
  observe() {}
  disconnect() {}
};
const { createRoot } = await import('react-dom/client');
const { mock } = await import('../apimock');
mock.call = (async () => null) as typeof mock.call;
const { FolderBannerView } = await import('./FolderBanner');
const { setPreviewCover } = await import('../previewgate');
const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));
let root: any = null;
afterEach(() => {
  root?.unmount();
  setPreviewCover('test', false);
  (globalThis as any).IntersectionObserver = was;
});

const show = async (kind: 'video' | 'gif') => {
  root?.unmount();
  root = createRoot(page.doc.body.appendChild(page.doc.createElement('div')));
  const none = () => {};
  root.render(<FolderBannerView banner={{ folder: 1, media: 7, kind, y: 0.5, width: 1600, height: 400 } as any} title="Trip" note={null} preview="all" scroller={{ current: null }}
    editing={false} onReposition={none} onEditDone={none} onChange={none} onRemove={none} />);
  await sleep(40);
};

it('rests out of sight, and coming back from the viewer doesn’t start it there', async () => {
  await show('video');
  const v = page.doc.querySelector('video');
  let still = true;
  const state = () => (still ? 'rests' : 'plays');
  Object.defineProperty(v, 'paused', { get: () => still });
  v.play = async () => { still = false; };
  v.pause = () => { still = true; };
  await v.play();
  seen!(false);
  await sleep(20);
  expect(state()).toBe('rests');
  setPreviewCover('test', true);
  await sleep(20);
  setPreviewCover('test', false);
  await sleep(20);
  expect(state()).toBe('rests');
  seen!(true);
  await sleep(20);
  expect(state()).toBe('plays');
  setPreviewCover('test', true);
  await sleep(20);
  expect(state()).toBe('rests');
  setPreviewCover('test', false);
  await sleep(20);
  expect(state()).toBe('plays');

  await show('gif');
  const moving = () => page.doc.querySelectorAll('.fbanner-full').length;
  expect(moving()).toBe(1);
  seen!(false);
  await sleep(20);
  expect(moving()).toBe(0);
  seen!(true);
  await sleep(20);
  expect(moving()).toBe(1);
});
