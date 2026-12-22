// The river's keys and wheel in a pretend page (the drawing itself is left out), and what a card's depth is.
/* eslint-disable @typescript-eslint/no-explicit-any */
import { afterEach, describe, expect, it, vi } from 'vitest';
import { event, makePage, page } from '../../testing/fakepage';

makePage();
const did: string[] = [];
vi.mock('./engine', async (real) => ({
  ...(await real<typeof import('./engine')>()),
  grainTile: () => '',
  RiverEngine: class {
    start() {} destroy() {} setCovered() {} setItems() {} setGone() {} refresh() {} pointer() {}
    togglePause() { did.push('pause'); }
    faster(by: number) { did.push(`faster ${by}`); }
    wheel() { did.push('wheel'); }
    pointed() { return 0; }
    get holding() { return false; }
  },
}));
const { createRoot } = await import('react-dom/client');
const { default: River } = await import('./River');
const { isCleanFullscreen, setCleanFullscreen } = await import('../../fullscreen');
const { RiverEngine: Real } = await vi.importActual<typeof import('./engine')>('./engine');

const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));
let root: { unmount: () => void } | null = null;
async function open() {
  const r = createRoot(page.doc.body.appendChild(page.doc.createElement('div')) as any);
  root = r;
  r.render(<River title="t" kicker="k" items={[{ id: 1, kind: 'image', name: 'a', aspect: 1, preview: false, thumb: true }]} sources={{} as any} covered={false}
    onOpen={() => {}} onFavourite={async () => { did.push('favourite'); return ''; }} onClose={() => did.push('close')} />);
  await sleep(150);
}
afterEach(async () => {
  root?.unmount();
  root = null;
  for (const c of [...page.doc.body.childNodes]) c.remove();
  did.length = 0;
  await setCleanFullscreen(false);
});
const $ = (s: string): any => page.doc.querySelector(s);
const key = async (el: any, k: string) => {
  el.dispatchEvent(event('keydown', { key: k }));
  await sleep(20);
};

describe('the river', () => {
  it('a slider that was just used keeps its arrows, not Esc, Space and F', async () => {
    await open();
    const slider = $('.rv-bar input');
    await key(slider, 'ArrowRight');
    expect(did).toEqual([]);
    for (const k of [' ', 'f', 'Escape']) await key(slider, k);
    expect(did).toEqual(['pause', 'favourite', 'close']);
  });

  it('F11 is full screen; Esc leaves that first, and so does closing the river', async () => {
    await open();
    await key(page.doc.body, 'F11');
    expect(isCleanFullscreen()).toBe(true);
    expect(page.doc.body.classList.contains('clean-fs')).toBe(true);
    await key(page.doc.body, 'Escape');
    expect(isCleanFullscreen()).toBe(false);
    expect(did).toEqual([]);
    await key(page.doc.body, 'Escape');
    expect(did).toEqual(['close']);
    await key(page.doc.body, 'F11');
    root!.unmount();
    root = null;
    await sleep(20);
    expect(isCleanFullscreen()).toBe(false);
  });

  it('the wheel scrolls the people list, and is the current everywhere else', async () => {
    await open();
    const faces = page.doc.querySelectorAll('.rv-seg button').find((b: any) => b.textContent === 'Faces');
    faces.dispatchEvent(event('click'));
    await sleep(100);
    $('.rv-pick').dispatchEvent(event('click'));
    await sleep(100);
    const over = event('wheel', { deltaY: 100, deltaMode: 0 });
    $('.rv-pop-row').dispatchEvent(over);
    expect([did, over.defaultPrevented]).toEqual([[], false]);
    $('.rv-stage').dispatchEvent(event('wheel', { deltaY: 100, deltaMode: 0 }));
    expect(did).toEqual(['wheel']);
  });

  it('a picture frozen in the front row stays in front when the mouse leaves it', () => {
    const el = { classList: { remove() {}, add() {}, toggle() {} }, style: { zIndex: '' } };
    const drifter = { key: 1, layer: 4, frozen: true, item: 0 }; // (its card was made for the far row)
    const river: any = Object.create(Real.prototype);
    Object.assign(river, { hovered: drifter, cards: new Map([[1, { el, layer: 0 }]]), items: [{ kind: 'image' }], root: el, plan() {} });
    river.setHover(null);
    expect(el.style.zIndex).toBe('55');
  });
});
