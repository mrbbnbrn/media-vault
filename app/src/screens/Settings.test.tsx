// The real Settings pages over the browser preview's pretend backend, in node: every setting has its
// explanation beside it, the list the search uses (settingsindex.ts) is what the pages say, a setting
// that was found is shown and marked, and "Free up space" deletes nothing without its question.
//
// Added or reworded a setting? `npx vitest run -u src/screens/Settings.test.tsx` writes the list again.

import { afterEach, describe, expect, it, vi } from 'vitest';
import { event, makePage, page } from '../testing/fakepage';
import type { SettingsPage } from '../settingslink';
import type { SettingEntry } from '../settingssearch';

vi.setConfig({ testTimeout: 40_000 });

makePage();
const { createRoot } = await import('react-dom/client');
const { mock, mockEmit } = await import('../apimock');
const { currentConfig, setPrefsConfig } = await import('../prefs');
const { Settings, SETTINGS_PAGES } = await import('./Settings');
const { ALSO, findSettings, plainTitle } = await import('../settingssearch');
const { spaceRows } = await import('../components/FreeSpace');
const { clearJobs, jobList, listenForJobs } = await import('../jobs');
listenForJobs();
const { setViewOpener } = await import('../folderlink');

const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));
async function until(what: () => unknown, say: string) {
  for (const end = Date.now() + 15_000; !what();) {
    if (Date.now() > end) throw new Error(`never happened: ${say}`);
    await sleep(5);
  }
  await sleep(20);
}

/** A vault with something of everything in it. */
const SIZES: Record<string, unknown> = {
  library_stats: { items: 900, bytes: 90e9, folders: 1, tags: 0, favourites: 0, neverViewed: 0, totalViews: 0, trashItems: 12, trashBytes: 4e9, byKind: [], byFolder: [], byMonth: [], mostViewed: [] },
  storage_info: { files: 14, totalBytes: 120e9, packFiles: 4, reclaimableBytes: 5e9, looseObjects: 2 },
  cache_info: { thumbs: 900, thumbBytes: 1e9, previews: 80, previewBytes: 3e9, pages: 4, pageBytes: 1e6 },
  data_info: { faces: 300, faceBytes: 2e6, clipItems: 5, clipBytes: 1e6, backups: 5, backupBytes: 8e8, libraryBytes: 1e8 },
  derived_stats: { depthCount: 50, depthBytes: 6e9, outlineCount: 40, outlineBytes: 1e9, layerCount: 0, layerBytes: 0, trackCount: 3, trackBytes: 20e9 },
  strays_info: { count: 2, bytes: 1e5, missing: 0, tell: false },
  old_models: 0,
  engine_info: { mode: 'builtin', available: true, version: '1' },
  second_status: { notPossible: null, running: null, copy: { path: 'E:\\copy', here: true, when: 'day', remindDays: 14, updatedAt: 1.7e12, items: 9, bytes: 9e9, checkedAt: null, check: '', checkOk: true,
    oldPassword: false, repairable: 0, lost: 0, ask: null, full: false, trouble: null } },
};
const calls: string[] = [];
const deleted: unknown[] = [];
const preview = mock.call;
mock.call = (async (cmd: string, a: Record<string, unknown>) => {
  calls.push(cmd);
  if (cmd in SIZES) return structuredClone(SIZES[cmd]);
  if (cmd === 'empty_trash') return 12;
  if (cmd === 'delete_data') {
    deleted.push(a.what);
    return 'Deleted.';
  }
  if (cmd === 'storage_task') {
    // Done before the answer is back, as a quick one is.
    mockEmit('storage-done', { task: a.task, ok: true, message: 'Done.' });
    return null;
  }
  return preview(cmd, a);
}) as typeof mock.call;

const app: any = structuredClone(mock.state);
app.session = { path: 'D:\\v', name: 'v', items: 10, folders: 3, needsNewPassword: false, hasPassword: true, encrypted: true, converting: null, restoredFromBackup: null };
setPrefsConfig(app.config);
const nav: any = { app, go: () => {}, refresh: async () => app };

let root: { unmount: () => void } | null = null;
async function open(p?: SettingsPage) {
  const r = createRoot(page.doc.body.appendChild(page.doc.createElement('div')));
  root = r;
  r.render(<Settings nav={nav} page={p} />);
  await until(() => $('.settings main'), 'Settings opens');
  await sleep(120); // (what the page asks for has come)
}
afterEach(() => {
  root?.unmount();
  root = null;
  for (const c of [...page.doc.body.childNodes]) c.remove();
  calls.length = 0;
  clearJobs();
});
const $ = (s: string): any => page.doc.querySelector(s);
const $$ = (s: string): any[] => page.doc.querySelectorAll(s);
const click = async (e: any) => {
  if (!e) throw new Error('nothing to click');
  for (const t of ['pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click']) e.dispatchEvent(event(t));
  await sleep(30);
};
const button = (text: string, within = '') => $$(`${within} button`).find((b) => b.textContent.includes(text));
const type = async (text: string) => {
  const box = $('.settings-search input');
  box.value = text;
  box.dispatchEvent(event('input'));
  await sleep(30);
};

/** The text under a heading: the paragraph right after it. */
const under = (h: any) => (h.nextSibling?.tagName === 'P' ? h.nextSibling.textContent : '');
const clean = (t: string | null | undefined) => (t ?? '').replace(/\s+/g, ' ').trim();

/** Every setting in `at`, as the search lists it. */
function settingsIn(at: any, p: SettingsPage, in3d = false): SettingEntry[] {
  return at.querySelectorAll('.setting, .setting3d, h2, h3').map((e: any) => {
    const row = e.classList.contains('setting');
    const row3d = e.classList.contains('setting3d');
    const title = row ? e.querySelector('.title').textContent : row3d ? e.querySelector('.check')?.textContent || e.previousSibling.textContent : e.textContent;
    const text = row ? e.querySelector('.desc')?.textContent : row3d ? e.querySelector('.note')?.textContent : under(e);
    return { page: p, title: plainTitle(title), text: clean(text), ...(in3d ? { in3d: true, tab: $('.tabs3d .on').dataset.tab } : {}) };
    // (The window's own title, and the version, which changes with every build.)
  }).filter((x: SettingEntry) => !(in3d && x.title === '3D settings') && !/^Media Vault /.test(x.title));
}

/** What a control is explained by: the text beside it, or under the heading of its group. */
function explanation(c: any): string {
  const row = c.closest('.setting');
  if (row) return clean(row.querySelector('.desc')?.textContent);
  const row3d = c.closest('.setting3d');
  if (row3d) return clean(row3d.querySelector('.note')?.textContent);
  const model = c.closest('.depth-model'); // a list of choices, each with its own line
  if (model) return clean(model.querySelector('.faint')?.textContent);
  const detail = c.closest('.depth-detail');
  if (detail) return clean(detail.querySelector('.faint')?.textContent);
  const group = c.closest('.section'); // a password form, the accent colours, a list of models
  return clean(group?.querySelector('p')?.textContent);
}
const CONTROLS = 'input, select, textarea, [role="switch"], [role="radiogroup"]';

describe('every setting', () => {
  const found: SettingEntry[] = [];
  const bare: string[] = [];
  const look = (at: any, p: SettingsPage, in3d = false) => {
    for (const c of at.querySelectorAll(CONTROLS)) if (explanation(c).length < 12) bare.push(`${p}: ${c.getAttribute('aria-label') ?? c.id}`);
    for (const s of settingsIn(at, p, in3d)) {
      if (s.text.length < 12 && at.querySelectorAll('.setting, .setting3d').some((e: any) => e.textContent.startsWith(s.title))) bare.push(`${p}: ${s.title}`);
      found.push(s);
    }
  };

  it('has a short explanation next to it, on every page and in the 3D settings window', async () => {
    for (const [p] of SETTINGS_PAGES) {
      await open(p);
      if (p === 'appearance') await until(() => $('#left-out'), 'the folders left out are looked up');
      // On a busy PC a row that is looked up first (the folders left out) comes later than that.
      for (let was = '', k = 0; k < 50 && was !== $('.settings main').textContent; k++) {
        was = $('.settings main').textContent;
        await sleep(150);
      }
      look($('.settings main'), p);
      if (p === 'ai') {
        await click($$('.setting').find((s) => s.querySelector('.title').textContent === '3D settings').querySelector('button'));
        await until(() => $('.modal .setting3d'), 'the 3D settings window opens');
        let rows = 0;
        for (const id of $$('.tabs3d button').map((b) => b.dataset.tab)) {
          await click($(`.tabs3d [data-tab="${id}"]`));
          const folded = $$('.modal .setting3d').length;
          for (let k = 0; k < 9 && $('.modal .amounts3d'); k++) await click($('.modal .amounts3d'));
          if (id === 'wiggle') expect([folded, $$('.modal .setting3d').length]).toEqual([1, 7]);
          rows += $$('.modal .setting3d').length;
          look($('.modal'), p, true);
        }
        expect(rows).toBeGreaterThan(30);
      }
      root!.unmount();
      for (const c of [...page.doc.body.childNodes]) c.remove();
    }
    expect(bare).toEqual([]);
  });

  it('is in the list that is searched, as the pages say it now', async () => {
    const seen = new Set<string>();
    const list = found.filter((s) => {
      const k = `${s.page}|${s.in3d}|${s.title}`;
      return !seen.has(k) && !!seen.add(k);
    });
    expect(list.length).toBeGreaterThan(80);
    await expect(`// Every setting's name and explanation, for the search box in Settings. Written by
// screens/Settings.test.tsx from the real pages:
//   npx vitest run -u src/screens/Settings.test.tsx

import type { SettingEntry } from './settingssearch';

export const SETTINGS_INDEX: SettingEntry[] = [
${list.map((s) => `  ${JSON.stringify(s)},`).join('\n')}
];
`).toMatchFileSnapshot('../settingsindex.ts');
  });
});

describe('searching the settings', () => {
  const list: SettingEntry[] = [
    { page: 'viewer', title: 'Sharpen after smoothing', text: 'A light pass.' },
    { page: 'appearance', title: 'Compact sidebar', text: 'Only icons and small pictures.' },
    { page: 'storage', title: 'Library backups', text: 'Sidebar, folders and tags.' },
  ];
  const name = (p: SettingsPage) => SETTINGS_PAGES.find(([id]) => id === p)![1];
  const titles = (q: string) => findSettings(q, name, list).map((e) => e.title);

  it('finds names first, then explanations and pages, whatever the accents', () => {
    expect(titles('sidebar')).toEqual(['Compact sidebar', 'Library backups']);
    expect(titles('PÍCTURES small')).toEqual(['Compact sidebar']);
    expect(titles('storage')).toEqual(['Library backups']);
    expect(titles('sidebar zebra')).toEqual([]);
    expect(titles('  ')).toEqual([]);
  });

  it('Enter goes to the setting on its page and marks it', async () => {
    await open('about');
    await type('tile corn');
    expect($('.settings-hit b').textContent).toBe('Tile corners');
    $('.settings-search input').dispatchEvent(event('keydown', { key: 'Enter' }));
    await until(() => $('.setting-found'), 'it is marked');
    expect($('.setting-found .title').textContent).toContain('Tile corners');
    expect($('.settings nav .active').textContent).toBe('Appearance');
    expect($('.settings-search input').value).toBe('');
  });

  it('offers only what is on the page now', async () => {
    const found = async (q: string) => {
      await type(q);
      await sleep(60);
      return $$('.settings-hit b').map((b) => b.textContent);
    };
    const session = app.session;
    const was = structuredClone(SIZES);
    try {
      await open('about');
      expect(await found('change password')).toContain('Change password');
      expect(await found('tidy storage')).toContain('Tidy storage');
      expect(await found('smart search')).toContain('Left over from smart search');
      root!.unmount();
      for (const c of [...page.doc.body.childNodes]) c.remove();
      app.session = { ...session, hasPassword: false };
      Object.assign(SIZES, {
        storage_info: { ...(was.storage_info as object), looseObjects: 0 }, strays_info: { count: 0, bytes: 0, missing: 0, tell: false },
        data_info: { ...(was.data_info as object), clipItems: 0, clipBytes: 0 },
      });
      await open('about');
      const all = [...await found('password'), ...await found('storage'), ...await found('smart search'), ...await found('without a place')];
      for (const t of ['Change password', 'Turn the password off', 'Tidy storage', 'Left over from smart search', 'Files without a place in the library']) expect(all).not.toContain(t);
      expect(await found('recovery key')).toContain('New recovery key');
      expect(await found('trash')).toContain('Trash');
    } finally {
      app.session = session;
      Object.assign(SIZES, was);
    }
  });

  it('opens the 3D settings window for a setting in there, also when its effect is off (its amounts are folded away)', async () => {
    expect(currentConfig()!.viewer.depthWiggle).toBeFalsy();
    for (const [q, title, tab] of [['wiggle speed', 'Wiggle speed', 'wiggle'], ['beat strength', 'Beat strength', 'motion'], ['softness', 'Depth softness', 'edges']]) {
      await open('about');
      await type(q);
      await click($('.settings-hit'));
      await until(() => $('.modal .setting-found'), 'it is marked');
      expect($('.setting-found').previousSibling.textContent).toBe(title);
      expect($('.tabs3d .on').dataset.tab).toBe(tab);
      root!.unmount();
      for (const c of [...page.doc.body.childNodes]) c.remove();
    }
  });

  it('finds ordinary words for the same thing, and American spelling', () => {
    const first = (q: string) => findSettings(q, name)[0]?.title;
    expect(first('color')).toBe('Accent colour');
    expect(first('minimized')).toBe('Lock when the app is minimised');
    expect(first('font')).toBe('Interface size');
    expect(first('autoplay')).toBeTruthy();
    for (const [q, title] of [['theme', 'Background'], ['sound', 'Play with sound'], ['volume', 'Volume'], ['restore', 'Library backups'], ['shortcut', 'Panic key'],
      ['minimize', 'Lock when the app is minimised'], ['remind', 'Second copy'], ['remind', 'Remind me'], ['update by itself', 'Update it by itself']]) {
      expect(findSettings(q, name).map((e) => e.title), q).toContain(title);
    }
    // Every setting that has extra words is still called that.
    const titles = new Set(findSettings('e', name).concat(findSettings('o', name)).map((e) => e.title));
    expect(Object.keys(ALSO).filter((t) => !titles.has(t))).toEqual([]);
  });

  it('offers the settings of the second copy only when there is one', async () => {
    const was = SIZES.second_status;
    const found = async () => {
      await open('about');
      await type('remind');
      await sleep(150);
      const t = $$('.settings-hit b').map((b) => b.textContent);
      root!.unmount();
      for (const c of [...page.doc.body.childNodes]) c.remove();
      return t;
    };
    expect(await found()).toContain('Remind me');
    SIZES.second_status = { notPossible: null, copy: null, running: null };
    try {
      expect(await found()).toEqual(['Second copy']);
    } finally {
      SIZES.second_status = was;
    }
  });

  it('opens on the page it was last on, unless one was asked for', async () => {
    await open();
    await click(button('Security', '.settings nav'));
    root!.unmount();
    await open();
    expect($('.settings nav .active').textContent).toBe('Security');
    root!.unmount();
    await open('phone');
    expect($('.settings nav .active').textContent).toBe('Phone transfer');
  });
});

describe('changing a setting', () => {
  const rowOf = (title: string) => $$('.setting').find((s) => s.querySelector('.title')?.textContent.startsWith(title));
  const put = async (box: any, v: string) => {
    box.value = v;
    box.dispatchEvent(event('input'));
    await sleep(20);
  };

  it('a click on its name or explanation switches it', async () => {
    await open('viewer');
    const row = () => rowOf('Sharpen after smoothing');
    const was = currentConfig()!.viewer.sharpen;
    await click(row().querySelector('.title'));
    expect(currentConfig()!.viewer.sharpen).toBe(!was);
    await click(row().querySelector('.desc'));
    expect(currentConfig()!.viewer.sharpen).toBe(was);
    await click(row().querySelector('.toggle'));
    expect(currentConfig()!.viewer.sharpen, 'the switch itself still counts once').toBe(!was);
  });

  it('a number can be typed in peace: it is used on Enter or when you leave the box', async () => {
    await open('viewer');
    const box = () => $('#seek-small');
    await put(box(), '');
    expect(box().value).toBe('');
    expect(currentConfig()!.viewer.seekSeconds).toBe(5);
    await put(box(), '1');
    await put(box(), '12');
    expect(currentConfig()!.viewer.seekSeconds).toBe(5);
    box().dispatchEvent(event('keydown', { key: 'Enter' }));
    await sleep(20);
    expect(currentConfig()!.viewer.seekSeconds).toBe(12);
    await put(box(), '9000');
    box().dispatchEvent(event('focusout'));
    await sleep(20);
    expect(currentConfig()!.viewer.seekSeconds).toBe(600);
    await put(box(), '');
    box().dispatchEvent(event('focusout'));
    await sleep(20);
    expect(currentConfig()!.viewer.seekSeconds, 'emptied: as it was').toBe(600);
    expect(box().value).toBe('600');
    // Leaving the page with the mouse's back button: what was typed counts too.
    await put(box(), '7');
    root!.unmount();
    root = null;
    await sleep(20);
    expect(currentConfig()!.viewer.seekSeconds).toBe(7);
  });

  it('the interface size changes when the slider is let go, not under the mouse', async () => {
    await open('appearance');
    await put($('#uiscale'), '1.25');
    await put($('#uiscale'), '1.5');
    expect(currentConfig()!.look.uiScale).toBe(1);
    expect(rowOf('Interface size').textContent).toContain('150%');
    $('#uiscale').dispatchEvent(event('pointerup'));
    await sleep(20);
    expect(currentConfig()!.look.uiScale).toBe(1.5);
  });

  it('a colour too dark to see is said and used lighter', async () => {
    await open('appearance');
    await put($('.swatch input'), '#7a0000');
    expect(currentConfig()!.accent).toBe('#7a0000');
    expect($('.settings main').textContent).toContain('too dark to see');
    await click(button('Teal'));
    expect($('.settings main').textContent).not.toContain('too dark to see');
  });
});

describe('Free up space', () => {
  const row = (id: string) => $(`[data-space="${id}"]`);

  it('lists what takes the room, biggest first, and nothing that is empty', async () => {
    await open('space');
    expect($$('[data-space]').map((r) => r.dataset.space)).toEqual(['files', 'tracks', 'maps', 'unused', 'trash', 'previews', 'thumbs', 'backups', 'faces', 'smart', 'strays']);
    expect(spaceRows({ stats: { trashBytes: 5, trashItems: 1, bytes: 0, items: 0 } as any, data: { faces: 0, faceBytes: 0, clipItems: 0, clipBytes: 9, backups: 0, backupBytes: 0, libraryBytes: 0 } }, true).map((r) => r.id)).toEqual(['trash']);
    // Items whose file is gone take no room, but this is the place to deal with them.
    expect(spaceRows({ oldModels: 3e8 }, true).map((r) => [r.id, r.bytes])).toEqual([['models', 3e8]]);
    expect(spaceRows({ oldModels: 0 }, true)).toEqual([]);
    expect(spaceRows({ strays: { count: 0, bytes: 0, missing: 4, tell: false } }, true).map((r) => r.title)).toEqual(['Items without their file · 4']);
  });

  it('asks before it deletes, every time', async () => {
    await open('space');
    for (const id of ['trash', 'tracks', 'maps', 'previews', 'thumbs', 'backups', 'faces', 'smart', 'strays']) {
      calls.length = 0;
      await click(row(id).querySelector('button'));
      expect($('[role="dialog"]'), id).toBeTruthy();
      expect(calls.filter((c) => /empty_trash|_clear|_remove|_delete|delete_|storage_task/.test(c)), id).toEqual([]);
      await click(button(id === 'strays' ? 'Leave them' : 'Cancel', '.modal'));
      expect($('[role="dialog"]'), id).toBeNull();
    }
    await click(row('trash').querySelector('button'));
    await click(button('Empty trash', '.modal'));
    expect(calls).toContain('empty_trash');
  });

  it('keeps the copy from before an update unless it is ticked', async () => {
    deleted.length = 0;
    const was = SIZES.data_info;
    SIZES.data_info = { ...(was as object), wayBackAt: 1.79e12, wayBackBytes: 1e6 };
    await open('space');
    for (const tick of [false, true]) {
      await click(row('backups').querySelector('button'));
      expect($('.modal')!.textContent).toContain('only way back');
      if (tick) {
        const box = $('.modal input');
        box.checked = true;
        await click(box);
      }
      await click(button('Delete', '.modal'));
    }
    expect(deleted).toEqual(['backups', 'backupsAndWayBack']);
    SIZES.data_info = was;
  });

  it('a quick clean-up is over when it is over', async () => {
    await open('space');
    await click(row('unused').querySelector('button'));
    expect(calls).toContain('storage_task');
    expect(jobList().filter((j) => !j.endedAt)).toEqual([]);
    expect(row('trash').querySelector('button').disabled).toBe(false);
  });

  it('leads to Statistics and Look-alikes for the originals', async () => {
    const went: unknown[] = [];
    setViewOpener((v) => went.push(v));
    await open('space');
    for (const b of row('files').querySelectorAll('button')) await click(b);
    expect(went).toEqual([{ kind: 'stats' }, { kind: 'lookalikes', folder: null }]);
  });
});
