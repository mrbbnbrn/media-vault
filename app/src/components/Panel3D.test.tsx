// The viewer's 3D menu: what a click changes, that every change can be taken back, that "Before" gives
// everything back, and that pointing at a motion saves nothing.

import { afterEach, describe, expect, it, vi } from 'vitest';
import { event, makePage, page } from '../testing/fakepage';
import type { ViewerSettings } from '../api';
import type { Set3d } from '../looks3d';

makePage();
const { createRoot } = await import('react-dom/client');
const { DEFAULT_VIEWER } = await import('../api');
const { mock } = await import('../apimock');
const { any3d, on3d } = await import('../looks3d');
const { saveViewerPrefs, setPrefsConfig, useViewerPrefs, viewerPrefs } = await import('../prefs');
const { Panel3D } = await import('./Panel3D');
vi.setConfig({ testTimeout: 20_000 });

/* eslint-disable @typescript-eslint/no-explicit-any */
const $ = (s: string): any => page.doc.querySelector(s);
const $$ = (s: string): any[] => page.doc.querySelectorAll(s);
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const click = async (e: any) => {
  if (!e) throw new Error('nothing to click');
  for (const t of ['pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click']) e.dispatchEvent(event(t, { button: 0 }));
  await sleep(25);
};
const button = (text: string) => $$('.panel-3d button').find((b) => b.textContent.includes(text));
const press = async (type: string) => {
  $('[data-hold]').dispatchEvent(event(type, { button: 0 }));
  await sleep(20);
};

let root: any = null;
const tried: unknown[] = [];
const said: string[] = [];
const naming: boolean[] = [];
/** Leaves out what the test says is not installed, like the viewer. */
let refuse: (keyof Set3d)[] = [];
/** How long asking for a model takes. */
let slow = 0;
const apply = async (patch: Set3d) => {
  if (patch.depthLift) await sleep(slow);
  const p = Object.fromEntries(Object.entries(patch).filter(([k]) => !refuse.includes(k as keyof Set3d))) as Set3d;
  if (!Object.keys(p).length) return false;
  void saveViewerPrefs(p);
  return true;
};
const restore = (p: Set3d) => void saveViewerPrefs(p);
const onTry = (c: unknown) => tried.push(c);
function Host({ video }: { video?: boolean }) {
  const prefs = useViewerPrefs();
  return (
    <Panel3D prefs={prefs} apply={apply} restore={restore} onTry={onTry} onClose={() => {}} onNaming={(on) => naming.push(on)} say={(t) => said.push(t)}
      moving={video ? { thing: 'video', has: null, prepare: { label: 'Prepare this video…', onSelect: () => said.push('prepare') } } : null} />
  );
}
let at: any = null;
async function open(viewer: Partial<ViewerSettings> = {}, video = false) {
  setPrefsConfig({ ...structuredClone(mock.state.config), viewer: { ...DEFAULT_VIEWER, ...viewer } });
  at = page.doc.body.appendChild(page.doc.createElement('div'));
  root = createRoot(at);
  root.render(<Host video={video} />);
  await sleep(40);
}
afterEach(async () => {
  root?.unmount();
  root = null;
  refuse = [];
  tried.length = said.length = naming.length = 0;
  slow = 0;
  page.doc.body.removeChild(at);
  await sleep(10);
});

describe('the 3D menu', () => {
  it('a look sets everything; what was set by hand is kept as a look first; Undo takes both back', async () => {
    await open({ depthMouse: true, depthReact: 2.2, depthBeat: true });
    await click($('[data-look="portrait"]'));
    expect(viewerPrefs()).toMatchObject({ depthLook: 'portrait', depthLift: true, depthFocus: true, depthShape: 'orbit', depthMouse: false, depthBeat: false });
    expect(viewerPrefs().depthLooks).toEqual([{ name: 'My settings', set: expect.objectContaining({ depthMouse: true, depthReact: 2.2, depthBeat: true }) }]);
    expect(said[0]).toContain('My settings');
    await click($$('.own3 .look3')[0]);
    expect(viewerPrefs()).toMatchObject({ depthLook: 'my:My settings', depthMouse: true, depthReact: 2.2, depthLift: false });
    await click(button('Undo'));
    expect(viewerPrefs()).toMatchObject({ depthLook: 'portrait', depthLift: true });
    await click(button('Undo'));
    expect(viewerPrefs()).toMatchObject({ depthLook: '', depthMouse: true, depthLift: false, depthLooks: [] });
    expect(button('Undo').disabled).toBe(true);
  });

  it('the three tabs: movement, effects with their amounts, edges', async () => {
    await open({ depthAuto: true });
    await click(button('With mouse'));
    expect(viewerPrefs()).toMatchObject({ depthMouse: true, depthWiggle: false });
    await click($('[data-tab3="effects"]'));
    await click($('[data-effect="lift"] [role="switch"]'));
    expect(viewerPrefs().depthLift).toBe(true);
    expect($('[data-effect="lift"] .det3 input')).toBeTruthy();
    expect($('[data-tab3="effects"] i').textContent).toBe('1');
    await click($('[data-effect="lift"] [role="switch"]'));
    expect(viewerPrefs().depthLift).toBe(false);
    expect($('.det3')).toBeFalsy();
    await click($('[data-tab3="edges"]'));
    await click(button('Crisp'));
    expect(viewerPrefs().depthCrisp).toBe(true);
    // No fill model is chosen: the finer fill can't be.
    expect(button('Fill in, finer').disabled).toBe(true);
    await click($$('.seg3 button').find((b) => b.textContent === 'Fill in'));
    expect(viewerPrefs()).toMatchObject({ depthLayered: true, depthFillSharp: false });
  });

  it('pointing at a motion shows it and saves nothing; a click keeps it; leaving the chooser stops trying', async () => {
    await open({ depthAuto: true });
    await click($('[data-tab3="move"]'));
    await click($('.cam3'));
    expect($$('[data-motion]').length).toBe(24);
    $('[data-motion="vertigo"]').dispatchEvent(event('pointerover'));
    await sleep(20);
    expect(tried[tried.length - 1]).toBe('vertigo');
    expect($('.why3').textContent).toContain('Vertigo');
    expect(viewerPrefs().depthShape).toBe('random');
    await click($('[data-motion="orbit"]'));
    expect(viewerPrefs()).toMatchObject({ depthShape: 'orbit', depthSmart: false, depthAuto: true });
    await click($('[data-motion="smart"]'));
    expect(viewerPrefs()).toMatchObject({ depthShape: 'orbit', depthSmart: true });
    await click(button('Back'));
    expect(tried[tried.length - 1]).toBeNull();
    expect($('.cam3').textContent).toContain('Smart');
  });

  it('Before shows how it was while it is held, and gives back what was made, also when the menu closes meanwhile', async () => {
    await open({ depthAuto: true, depthShape: 'circle' });
    await press('pointerdown');
    expect(said[0]).toContain('Nothing was changed');
    await click($('[data-look="popout"]'));
    const made = structuredClone(viewerPrefs());
    await press('pointerdown');
    expect(viewerPrefs()).toMatchObject({ depthShape: 'circle', depthSubjectOnly: false, depthLook: '' });
    await press('pointerup');
    expect(viewerPrefs()).toEqual(made);
    await press('pointerdown');
    root.unmount();
    root = null;
    await sleep(20);
    expect(viewerPrefs()).toEqual(made);
  });

  it('your own looks: saved, deleted and brought back', async () => {
    await open({ depthAuto: true, depthSpeed: 3 });
    await click(button('Save mine'));
    expect(naming).toEqual([true]);
    $('.name3').dispatchEvent(event('submit'));
    await sleep(25);
    expect(naming).toEqual([true, false]);
    expect(viewerPrefs().depthLooks?.map((l) => [l.name, l.set.depthSpeed])).toEqual([['My look', 3]]);
    expect(viewerPrefs().depthLook).toBe('my:My look');
    await click($('.drop3'));
    expect(viewerPrefs().depthLooks).toEqual([]);
    await click(button('Undo'));
    expect(viewerPrefs().depthLooks?.length).toBe(1);
  });

  it('the switch turns 3D off and on again without losing anything; a change turns it on', async () => {
    await open({ depthMouse: true, depthLift: true });
    await click($('.sw3.big'));
    expect(viewerPrefs()).toMatchObject({ depthOff: true, depthMouse: true, depthLift: true });
    await click($('.sw3.big'));
    expect(viewerPrefs().depthOff).toBe(false);
    await click($('.sw3.big'));
    await click($('[data-tab3="move"]'));
    await click(button('By itself'));
    expect(on3d(viewerPrefs(), false)).toBe(true);
  });

  it('with nothing in 3D chosen, the switch starts the gentle motion', async () => {
    await open();
    expect(any3d(viewerPrefs())).toBe(false);
    await click($('.sw3.big'));
    expect(viewerPrefs().depthAuto).toBe(true);
  });

  it('what can not be used is not a step to undo', async () => {
    await open({ depthAuto: true });
    refuse = ['depthLift', 'depthOff'];
    await click($('[data-tab3="effects"]'));
    await click($('[data-effect="lift"] [role="switch"]'));
    expect(viewerPrefs().depthLift).toBe(false);
    expect(button('Undo').disabled).toBe(true);
  });

  it('quick clicks take effect in order, also when the first one has to ask for models', async () => {
    slow = 120;
    await open({ depthAuto: true });
    void click($('[data-look="portrait"]'));
    await sleep(10);
    await click($('[data-look="calm"]'));
    await sleep(200);
    expect(viewerPrefs()).toMatchObject({ depthLook: 'calm', depthLift: false });
    void click($('[data-look="portrait"]'));
    await sleep(10);
    await press('pointerdown');
    await press('pointerup');
    await sleep(200);
    expect(viewerPrefs()).toMatchObject({ depthLook: 'portrait', depthLift: true });
    void click($('[data-look="calm"]'));
    await sleep(10);
    void click($('[data-look="popout"]'));
    await click(button('Undo'));
    await sleep(250);
    expect(viewerPrefs().depthLook).toBe('calm');
  });

  it('the GIF width can be taken back too, and what can not be seen on a still camera is said', async () => {
    await open({ depthWiggle: true });
    await click($('[data-tab3="move"]'));
    expect($$('.panel-3d .w3').some((x) => x.textContent.includes('Auto strength'))).toBe(true);
    await click(button('More'));
    await click(button('800 px'));
    expect(viewerPrefs().depthWiggleGifWidth).toBe(800);
    await click(button('Undo'));
    expect(viewerPrefs()).toMatchObject({ depthWiggleGifWidth: 640, depthWiggle: true });
    await click(button('Still'));
    expect($('.need3')).toBeFalsy();
    await click($('[data-tab3="edges"]'));
    await click(button('Crisp'));
    expect($('.need3').textContent).toContain('Crisp edges');
    await click(button('let it move'));
    expect(viewerPrefs().depthAuto).toBe(true);
    expect($('.need3')).toBeFalsy();
  });

  it('what is chosen on a video leaves the pictures their Wiggle and Smart camera, and switches 3D on there', async () => {
    await open({ depthAuto: true, depthWiggle: true, depthSmart: true, depthShape: 'circle' }, true);
    await click($('[data-tab3="move"]'));
    await click(button('With mouse'));
    expect(viewerPrefs()).toMatchObject({ depthMouse: true, depthWiggle: true, depthMoving: true });
    await click(button('By itself'));
    await click($('.cam3'));
    await click($('[data-motion="slide"]'));
    expect(viewerPrefs()).toMatchObject({ depthShape: 'slide', depthSmart: true, depthWiggle: true, depthMoving: true });
  });

  it('a video has its movement and its own preparing, and no looks that need a still picture', async () => {
    await open({ depthAuto: true }, true);
    expect($('[data-look]')).toBeFalsy();
    expect($$('.tabs3 button').map((b) => b.textContent)).toEqual(['Movement', 'This video']);
    expect($('.sw3.big').getAttribute('aria-checked')).toBe('false');
    await click($('.sw3.big'));
    expect(viewerPrefs().depthMoving).toBe(true);
    await click($('[data-tab3="video"]'));
    await click(button('Prepare this video'));
    expect(said).toContain('prepare');
  });
});
