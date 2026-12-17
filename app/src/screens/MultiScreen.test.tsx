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

/** The vault: its settings, its folders, what is asked of it. */
let ui: Map<string, string>;
let folders: { id: number; name: string; parentId: null }[];
let asked: Record<string, unknown>[];
let fails: Set<string>;
/** Answers about items that are held back (null: they come at once). */
let held: (() => void)[] | null;
/** What happens while the last set-up is being read. */
let slow: (() => unknown) | null = null;
const preview = mock.call;
mock.call = (async (cmd: string, a: Record<string, unknown>) => {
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
      return [{ id: 1, kind: 'image', name: 'a.jpg', folderId: 1, width: 10, height: 10, tags: [], mime: 'image/jpeg' }];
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
let host: any = null;
async function open(from: any = { kind: 'folders' }) {
  host = page.doc.body.appendChild(page.doc.createElement('div'));
  const r = createRoot(host);
  root = r;
  r.render(<MultiScreen nav={nav} vault from={from} onBack={() => {}} />);
  await sleep(150);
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
    await sleep(100);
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
    await sleep(100);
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
