// Multi-screen comes back as it was left, with the real screen over a pretend vault: the last set-up is
// in the vault's own settings, a panel whose folder is gone is empty, nothing half loaded is ever kept,
// and with no set-up yet the first panel shows the folder you came from.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { event, makePage, page } from '../testing/fakepage';

/** Files dropped from Windows go to this. */
const drops = vi.hoisted(() => ({ to: null as ((paths: string[], target: string | null) => void) | null }));
vi.mock('../drop', async (real) => ({ ...(await real<typeof import('../drop')>()), setDropHandler: (h: typeof drops.to) => { drops.to = h; } }));

vi.setConfig({ testTimeout: 30_000 });

makePage();
const { createRoot } = await import('react-dom/client');
const { mock } = await import('../apimock');
const { lockListeners } = await import('../mockbus');
const { setPrefsConfig } = await import('../prefs');
const { MultiScreen } = await import('./MultiScreen');
const { forgetVault } = await import('../vaultclosed');
const { sourceOf } = await import('../multiscreenmemory');
const { anythingPlaying } = await import('../activity');

/** The vault: its settings, its folders, what is asked of it. */
let ui: Map<string, string>;
let folders: { id: number; name: string; parentId: null }[];
let asked: Record<string, unknown>[];
let fails: Set<string>;
/** Answers about items that are held back (null: they come at once). */
let held: (() => void)[] | null;
/** What happens while the last set-up is being read. */
let slow: (() => unknown) | null = null;
/** What every query finds. */
let items: any[];
const picture = (id: number, name = `${id}.jpg`) => ({ id, kind: 'image', name, ext: name.split('.')[1], folderId: 1, width: 10, height: 10, weight: 1, tags: [], mime: 'image/jpeg' });
const preview = mock.call;
let lastCall = 0;
mock.call = (async (cmd: string, a: Record<string, unknown>) => {
  lastCall = Date.now();
  if (fails.has(cmd)) throw 'the drive is gone';
  switch (cmd) {
    case 'ui_get': {
      const f = slow;
      slow = null;
      if (f) {
        await sleep(60);
        await f();
        await sleep(60);
      }
      return ui.get(a.key as string) ?? null;
    }
    case 'ui_set': return void ui.set(a.key as string, a.value as string);
    case 'library_folders': return structuredClone(folders);
    case 'query_items': {
      asked.push(a.filter as Record<string, unknown>);
      const h = held;
      if (h) await new Promise<void>((r) => h.push(r));
      return structuredClone(items);
    }
    default: return preview(cmd, a);
  }
}) as typeof mock.call;

const app: any = structuredClone(mock.state);
app.session = { path: 'D:\\v', name: 'v' };
setPrefsConfig(app.config);
const nav: any = { app, go: () => {}, refresh: async () => app };
const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));

let root: { unmount: () => void } | null = null;
let shownIn: any[] = [];
let host: any = null;
async function open(from: any = { kind: 'folders' }) {
  host = page.doc.body.appendChild(page.doc.createElement('div'));
  const r = createRoot(host);
  root = r;
  r.render(<MultiScreen nav={nav} vault from={from} onBack={() => {}} onShowFolder={(f, i) => { shownIn.push([f, i]); }} />);
  // (Until it has asked for everything it wants.)
  do await sleep(400); while (Date.now() - lastCall < 350);
}
async function leave() {
  root?.unmount();
  root = null;
  await sleep(20);
  if (host) page.doc.body.removeChild(host);
  host = null;
}
/** As App does it: the modules that stop at once, then everything that remembers something. */
const lock = () => {
  for (const f of lockListeners) f('manual' as never);
  forgetVault();
};
const kept = () => (ui.has('multiscreen') ? JSON.parse(ui.get('multiscreen')!) : null);
const folderSource = (id: number, name: string) => ({ t: 'folder', id, name, recursive: true });
const SETTINGS = { n: 2, layout: '2', master: 0.35, panels: [{ source: folderSource(1, 'Alpha'), settings: { speed: 0.5 } }, { source: { t: 'favourites' }, settings: {} }] };

beforeEach(() => {
  ui = new Map();
  folders = [{ id: 1, name: 'Alpha', parentId: null }, { id: 2, name: 'Beta', parentId: null }];
  asked = [];
  fails = new Set();
  held = null;
  items = [picture(1, 'a.jpg')];
});
afterEach(async () => {
  await leave();
  lock();
});

describe('Multi-screen', () => {
  it('starts with the folder you came from when there is no set-up yet, and keeps that', async () => {
    await open({ kind: 'folder', id: 2 });
    expect(asked).toEqual([{ folder: 2, recursive: true }]);
    await leave();
    expect(kept().panels[0].source).toEqual(folderSource(2, 'Beta'));
  });

  it('comes back as it was left, after the vault was closed', async () => {
    ui.set('multiscreen', JSON.stringify(SETTINGS));
    folders[0].name = 'Alpha 2026'; // renamed since
    await open({ kind: 'folder', id: 2 });
    expect(asked).toEqual([{ folder: 1, recursive: true }, { favouritesOnly: true }]);
    await leave();
    const s = kept();
    expect([s.layout, s.master, s.panels.length]).toEqual(['2', 0.35, 2]);
    expect(s.panels[0]).toMatchObject({ source: folderSource(1, 'Alpha 2026'), settings: { speed: 0.5 } });
    expect(s.panels[1].source).toEqual({ t: 'favourites' });
  });

  it('what was chosen before the last set-up came back stays, the rest comes back', async () => {
    ui.set('multiscreen', JSON.stringify(SETTINGS));
    slow = () => drops.to!(['C:\\x.jpg'], 'player:0');
    await open();
    await sleep(600);
    await leave();
    const s = kept();
    expect(s.panels.map((p: any) => p.source?.t)).toEqual(['local', 'favourites']);
    expect([s.panels[0].settings.speed, s.master]).toEqual([0.5, 0.35]);
  });

  it('a layout chosen before the last set-up came back stays, with what the panels played', async () => {
    ui.set('multiscreen', JSON.stringify(SETTINGS));
    slow = async () => {
      for (const b of page.doc.querySelectorAll('button') as any[]) if (b.textContent.trim() === 'Wall') b.dispatchEvent(event('click'));
      await sleep(20);
    };
    await open();
    await sleep(600);
    await leave();
    expect([kept().layout, kept().panels[0].source]).toEqual(['wall', folderSource(1, 'Alpha')]);
  });

  it('a folder that is gone leaves its panel empty', async () => {
    ui.set('multiscreen', JSON.stringify(SETTINGS));
    folders.shift();
    await open();
    await leave();
    expect(kept().panels.map((p: any) => p.source)).toEqual([null, { t: 'favourites' }]);
  });

  it('leaving before everything is there loses nothing', async () => {
    const before = JSON.stringify(SETTINGS);
    ui.set('multiscreen', before);
    held = [];
    await open();
    expect(held.length).toBe(2);
    await leave();
    expect(ui.get('multiscreen')).toBe(before);
    held.forEach((go) => go());
    held = null;
    // Opened again in the same session: still the last set-up, not the empty panels from a moment ago.
    asked = [];
    await open();
    expect(asked.length).toBe(2);
  });

  it.each(['library_folders', 'ui_get'])('a vault that does not answer (%s) loses nothing', async (cmd) => {
    const before = JSON.stringify(SETTINGS);
    ui.set('multiscreen', before);
    fails.add(cmd);
    await open();
    await leave();
    expect(ui.get('multiscreen')).toBe(before);
  });

  it('a panel that cannot be filled today says so, and shows the same another day', async () => {
    ui.set('multiscreen', JSON.stringify(SETTINGS));
    fails.add('query_items');
    await open();
    expect(page.doc.querySelectorAll('.error-text').length).toBe(2);
    await leave();
    expect(kept().panels[0].source).toEqual(folderSource(1, 'Alpha'));
  });

  it('nothing is written once the vault is locked', async () => {
    await open({ kind: 'folder', id: 2 });
    lock();
    ui = new Map(); // another vault
    await leave();
    await sleep(1700);
    expect(ui.has('multiscreen')).toBe(false);
  });

  // ---- several windows ----
  const two = (order?: string, more: any = {}) => JSON.stringify({ layout: '2', master: 1, panels: [0, 1].map(() => ({ source: folderSource(1, 'Alpha'), settings: { ...(order ? { order } : {}), imageSeconds: 600 }, ...more })) });
  const many = () => Array.from({ length: 10 }, (_, i) => picture(i + 1, `${String.fromCharCode(97 + i)}.jpg`));
  const press = async (key: string) => {
    page.doc.body.dispatchEvent(event('keydown', { key }));
    await sleep(60);
  };
  /** (React tells it a moment after it has drawn.) */
  const soon = async (what: () => boolean) => {
    for (const end = Date.now() + 5000; !what() && Date.now() < end;) await sleep(10);
    expect(what()).toBe(true);
  };
  const click = async (b: any) => {
    b.dispatchEvent(event('click'));
    await sleep(80);
  };
  const named = (text: string, from: any = page.doc) => from.querySelectorAll('button').find((b: any) => b.textContent.trim() === text || b.getAttribute('aria-label') === text);
  const panels = () => page.doc.querySelectorAll('.panel');
  const playing = () => panels().map((p: any) => p.querySelector('.pbtn.main').getAttribute('aria-label') === 'Pause');

  it('two windows with the same folder start at different places, and each comes back where it was', async () => {
    items = many();
    ui.set('multiscreen', two('nameAsc'));
    await open();
    await click(named('Next', panels()[1]));
    await leave();
    expect(kept().panels.map((p: any) => p.at)).toEqual(['v1', 'v7']);
    await open(); // in the same session
    await leave();
    expect(kept().panels.map((p: any) => p.at)).toEqual(['v1', 'v7']);
    lock();
    await open(); // and after the vault was closed
    await leave();
    expect(kept().panels.map((p: any) => p.at)).toEqual(['v1', 'v7']);
    expect(kept().panels[0].settings.order).toBe('nameAsc'); // (a set-up keeps its own order)
  });

  it('new panels are shuffled, and one click gives a source to every window, each at its own spot', async () => {
    items = many();
    await open({ kind: 'folder', id: 1 });
    await click(named('Source…', panels()[0]));
    await click(page.doc.querySelectorAll('.menu-item').find((b: any) => b.textContent.includes('Same in every window')));
    await leave();
    const p = kept().panels;
    expect(p.map((x: any) => x.source?.id)).toEqual([1, 1, 1, 1]);
    expect(p.map((x: any) => x.settings.order)).toEqual(['shuffle', 'shuffle', 'shuffle', 'shuffle']);
    expect(new Set(p.map((x: any) => x.at)).size).toBe(4);
  });

  it('watching one alone: Space and the keys act on that one only', async () => {
    items = many();
    ui.set('multiscreen', two('nameAsc'));
    await open();
    await click(named('Watch this one alone', panels()[1]));
    expect(playing()).toEqual([false, true]);
    await press(' ');
    expect(playing()).toEqual([false, false]);
    expect(named('Play')).toBeTruthy();
    await press(' ');
    expect(playing()).toEqual([false, true]);
    await press('1'); // (that window can't be seen)
    await press('ArrowRight');
    await press('Escape');
    expect(playing()).toEqual([true, true]);
    await leave();
    expect(kept().panels.map((p: any) => p.at)).toEqual(['v1', 'v7']);
  });

  it('a layout chosen from the menu while one is alone shows all its windows', async () => {
    items = many();
    ui.set('multiscreen', two('nameAsc'));
    const was = mock.call;
    mock.call = (async (cmd: string, a: any) => (cmd === 'list_named' ? (a.kind === 'layout' ? [{ id: 5, name: 'Mine', settings: JSON.parse(two()) }] : []) : was(cmd as never, a))) as typeof mock.call;
    try {
      await open();
      await click(named('Watch this one alone', panels()[1]));
      expect(page.doc.querySelectorAll('.panel.solo').length).toBe(1);
      await click(named('Layouts ▾'));
      await click(page.doc.querySelectorAll('.menu-item').find((b: any) => b.textContent.includes('Mine') && !b.textContent.includes('Delete')));
      expect(page.doc.querySelectorAll('.panel.solo').length).toBe(0);
    } finally {
      mock.call = was;
    }
  });

  it('a wall counts as playing until it is paused, and leaves out what the window cannot show', async () => {
    items = [picture(1, 'a.heic'), picture(2, 'b.jpg')];
    await open({ kind: 'folder', id: 1 });
    await leave();
    expect(kept().panels[0].at).toBe('v2');
    ui.set('multiscreen', JSON.stringify({ layout: 'wall', master: 1, panels: [], wall: { source: folderSource(1, 'Alpha'), count: 12, speed: 'calm' } }));
    lock();
    await open();
    expect(page.doc.querySelectorAll('.wall-tile').every((t: any) => t.getAttribute('title').startsWith('b.jpg'))).toBe(true);
    await soon(() => anythingPlaying() === true);
    await press(' ');
    await soon(() => anythingPlaying() === false);
    await press(' ');
    await soon(() => anythingPlaying() === true);
    await leave();
    await soon(() => anythingPlaying() === false);
  });

  it('F marks the wall tile under the mouse, Ctrl+Z undoes it, and the right-click menu has it too', async () => {
    const hearts = new Set<number>();
    const was = mock.call;
    mock.call = (async (cmd: string, a: any) => {
      if (cmd === 'get_item') return { ...picture(a.id), favourite: hearts.has(a.id) };
      if (cmd === 'set_favourite') return void a.ids.forEach((i: number) => ((a.favourite ?? a.on) ? hearts.add(i) : hearts.delete(i)));
      return was(cmd as never, a);
    }) as typeof mock.call;
    try {
      items = [picture(4, 'd.jpg')];
      ui.set('multiscreen', JSON.stringify({ layout: 'pulse', master: 1, panels: [], wall: { source: folderSource(1, 'Alpha'), count: 12, speed: 'calm' } }));
      await open();
      const tile = page.doc.querySelector('[data-item]');
      page.under = tile;
      await press('f');
      await sleep(60);
      expect([...hearts]).toEqual([4]);
      expect(page.doc.querySelectorAll('.tile-heart').length).toBe(1);
      page.doc.body.dispatchEvent(event('keydown', { key: 'z', ctrlKey: true }));
      await sleep(100);
      expect(hearts.size).toBe(0);
      tile.dispatchEvent(event('contextmenu'));
      await sleep(80);
      const act = (text: string) => page.doc.querySelectorAll('.menu-item').find((b: any) => b.textContent.includes(text));
      await click(act('Add to favourites'));
      await sleep(60);
      expect([...hearts]).toEqual([4]);
      tile.dispatchEvent(event('contextmenu'));
      await sleep(80);
      expect(act('Remove from favourites')).toBeTruthy();
      await click(act('Show in folder'));
      expect(shownIn).toEqual([[1, 4]]);
    } finally {
      mock.call = was;
      page.under = null;
    }
  });

  it('Mosaic and Breathe have a volume while their sound is on', async () => {
    const slider = () => page.doc.querySelectorAll('input').find((i: any) => i.getAttribute('aria-label') === 'Master volume');
    for (const [layout, more] of [['mosaic', { mosaic: { sound: true } }], ['breathe', { breathe: { sound: true } }]] as const) {
      ui.set('multiscreen', JSON.stringify({ layout, master: 0.4, panels: [], wall: { source: folderSource(1, 'Alpha'), count: 12, speed: 'calm' }, ...more }));
      lock();
      await open();
      expect(slider()).toBeTruthy();
      await click(page.doc.querySelectorAll('button').find((b: any) => /^ ?Sound (on|under)/.test(b.textContent)));
      expect(slider()).toBeUndefined();
      await leave();
    }
  });

  it('where the windows are never goes into the next vault', async () => {
    items = many();
    ui.set('multiscreen', two('nameAsc'));
    await open();
    await click(named('Next', panels()[1]));
    lock();
    ui = new Map();
    await leave();
    expect(ui.has('multiscreen')).toBe(false);
  });

  it('knows which pages of the library a panel can show', () => {
    expect(sourceOf({ kind: 'folder', id: 2 } as any, folders)).toEqual(folderSource(2, 'Beta'));
    expect(sourceOf({ kind: 'folder', id: 9 } as any, folders)).toBeNull();
    expect(sourceOf({ kind: 'folders' } as any, folders)).toBeNull();
    expect(sourceOf({ kind: 'favourites' } as any, folders)).toEqual({ t: 'favourites' });
    expect(sourceOf({ kind: 'stats' } as any, folders)).toBeNull();
    expect(sourceOf(undefined, folders)).toBeNull();
    const sun = { kind: 'search', tags: ['sun'], names: [], people: [] };
    expect(sourceOf(sun as any, folders)).toEqual({ t: 'tags', tags: ['sun'] });
    expect(sourceOf({ ...sun, within: 1 } as any, folders)).toBeNull();
    expect(sourceOf({ kind: 'folder', id: 2, filter: { kinds: ['video'] } } as any, folders)).toBeNull();
  });
});
