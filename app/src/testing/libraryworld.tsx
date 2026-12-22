// The real library screen (screens/Library.tsx) over a small made-up vault, in node.
// `world.db` is the vault; every backend call is answered from it (and noted in
// `world.log`), after `world.wait[command]` ms when a test wants a slow one.
/* eslint-disable @typescript-eslint/no-explicit-any */

import { event, makePage, page } from './fakepage';
import { fits } from '../mocknarrow';
import type { LibView } from '../screens/Library';
import type { Copied, DropSummary, FoldersProtected, Item, Kind, TrashView } from '../api';

makePage();
// (As in the app: keys only go to what is on top.)
await import('../keyguard');
const React = await import('react');
const { createRoot } = await import('react-dom/client');
const { mock, mockEmit } = await import('../apimock');
const { setPrefsConfig } = await import('../prefs');
const { Library } = await import('../screens/Library');
const { MessageStack } = await import('../components/Messages');
const { dismiss } = await import('../messages');
const { forgetVault } = await import('../vaultclosed');
export const undo = await import('../undo');

interface FakeFolder { id: number; name: string; parentId: number | null }
export const world = {
  folders: [] as FakeFolder[],
  items: [] as Item[],
  trash: new Set<number>(),
  /** Folders left out of the river. */
  leftOut: new Set<number>(),
  ui: {} as Record<string, string>,
  /** Commands called, with what was asked. */
  log: [] as [string, any][],
  /** How long (ms) a command takes; 2 when it isn't here. */
  wait: {} as Record<string, number>,
  /** Commands that fail, with the message. */
  fails: {} as Record<string, string>,
  protected: { favourites: 0, copies: 0, originals: 0, total: 0 } as FoldersProtected,
  /** Tags: their colour, the items and the folders that have them. */
  /** What `copy_into` and `inspect_drop` answer. */
  copied: { items: [], folders: [], error: null, cancelled: false } as Copied,
  dropped: { files: 1, folders: 0, archives: [], unsupported: 0 } as DropSummary,
  /** Deleted folders (what is inside: the items in the trash that are in them). */
  trashFolders: [] as TrashView['folders'],
  /** What opens which archive (not named here: anything does). */
  passwords: {} as Record<string, string>,
  tags: {} as Record<string, { color: string | null; items: number[]; folders: number[] }>,
};
/** Tags nothing has any more are forgotten, with their colour (like in the vault). */
const dropUnused = () => {
  world.tags = Object.fromEntries(Object.entries(world.tags).filter(([, x]) => x.items.length || x.folders.length));
};
const tagged = (t: string) => (world.tags[t] ??= { color: null, items: [], folders: [] });
export const calls = (cmd: string) => world.log.filter(([c]) => c === cmd);
export const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));
/** Lets React finish drawing, and what that started begin. */
async function settle() {
  for (let i = 0; i < 3; i++) {
    await sleep(4);
    await new Promise<void>((r) => setImmediate(r));
  }
}
/** Waits until something holds (a window's code can take seconds to load on a busy PC), then a moment more so what follows from it is done too. */
export async function until(what: () => unknown, say = 'what the test waits for') {
  for (const end = Date.now() + 15_000; !what();) {
    if (Date.now() > end) throw new Error(`never happened: ${say}`);
    await sleep(5);
  }
  await settle();
}

export const folder = (id: number, name: string, parentId: number | null = null): FakeFolder => ({ id, name, parentId });
export const item = (id: number, folderId: number | null, more: Partial<Item> = {}): Item => ({
  id, kind: 'image' as Kind, name: `item ${id}.jpg`, ext: 'jpg', size: 1000, width: 400, height: 300, durationMs: null, favourite: false, weight: 1,
  thumb: 'ok', thumbV: 'v', importedAt: 1000 + id, folderId, takenAt: 1000 + id, views: 0, deletedAt: null, preview: false, copyOf: null, linked: false,
  note: null, resumeMs: null, sketch: null, ...more,
} as Item);
export const inFolder = (id: number) => world.items.find((i) => i.id === id)!.folderId;

const alive = (i: Item) => !world.trash.has(i.id);
function cards() {
  return world.folders.map((f) => {
    const path: { id: number; name: string }[] = [];
    for (let p = world.folders.find((x) => x.id === f.parentId); p; p = world.folders.find((x) => x.id === p!.parentId)) path.unshift({ id: p.id, name: p.name });
    const items = world.items.filter((i) => i.folderId === f.id && alive(i)).length;
    return {
      ...f, path, depth: path.length, items, directItems: items, subfolders: world.folders.filter((x) => x.parentId === f.id).length, cover: null, coverKind: null,
      tags: Object.keys(world.tags).filter((t) => world.tags[t].folders.includes(f.id)), pinned: false, color: null, emoji: null, person: false, samples: [], note: null, createdAt: 1, bytes: 1, newest: 1, oldest: 1, coverFace: null, coverPos: null,
      leftOut: [f.id, ...path.map((p) => p.id).reverse()].find((x) => world.leftOut.has(x)) ?? null,
    };
  });
}
const below = (id: number): number[] => [id, ...world.folders.filter((f) => f.parentId === id).flatMap((f) => below(f.id))];
const isOut = (id: number | null): boolean => id != null && (world.leftOut.has(id) || isOut(world.folders.find((f) => f.id === id)?.parentId ?? null));
const query = (f: any) => {
  const list = world.items.filter((i) => alive(i) && (f?.folder === undefined || i.folderId === f.folder || (f.recursive && below(f.folder).includes(i.folderId!)))
    && (!f?.favouritesOnly || i.favourite) && (!f?.ids || f.ids.includes(i.id)) && (!f?.viewed || i.lastViewedAt != null) && (!f?.surprise || !isOut(i.folderId))
    && (f?.names ?? []).every((n: string) => i.name.includes(n)) && (f?.tags ?? []).every((t: string) => world.tags[t]?.items.includes(i.id)) && fits(i, f?.narrow, Object.values(world.tags).some((x) => x.items.includes(i.id))));
  return f?.viewed ? list.sort((a, b) => b.lastViewedAt! - a.lastViewedAt!) : list;
};
const set = (ids: number[], patch: Partial<Item>) => world.items.forEach((i) => { if (ids.includes(i.id)) Object.assign(i, patch); });

/** Folders in the trash. */
const goneFolders: FakeFolder[] = [];
/** Calls not answered yet. */
let open = 0;
mock.call = async (cmd: string, a: any) => {
  world.log.push([cmd, a]);
  open += 1;
  try {
    await sleep(world.wait[cmd] ?? 2);
  } finally {
    open -= 1;
  }
  if (world.fails[cmd]) throw new Error(world.fails[cmd]);
  // (Answers are copies, as they are from the real backend.)
  const answer = (): unknown => {
    switch (cmd) {
      case 'library_page': return { folders: cards(), tags: [], items: a.filter ? query(a.filter) : null };
      case 'library_folders': return cards();
      case 'query_items': return query(a.filter);
      case 'count_items': return query(a.filter).length;
      case 'viewed_forget': {
        const hit = world.items.filter((i) => i.lastViewedAt != null && (!a.ids || a.ids.includes(i.id)));
        const was = hit.map((i) => ({ id: i.id, at: i.lastViewedAt, views: 0, resumeMs: null }));
        hit.forEach((i) => { i.lastViewedAt = null; });
        return was;
      }
      case 'viewed_restore': a.was.forEach((w: any) => set([w.id], { lastViewedAt: w.at })); return null;
      case 'leave_out_folders': a.folders.forEach((x: number) => (a.out ? world.leftOut.add(x) : world.leftOut.delete(x))); return null;
      case 'set_weight': set(a.ids, { weight: a.weight }); return null;
      case 'ui_get': return world.ui[a.key] ?? null;
      case 'ui_set': world.ui[a.key] = a.value; return null;
      case 'continue_watching': return world.items.filter((i) => i.resumeMs != null).sort((x, y) => y.views - x.views);
      case 'get_item': return world.items.find((i) => i.id === a.id);
      case 'move_items':
        if (a.folder != null && !world.folders.some((f) => f.id === a.folder)) throw new Error('The target folder no longer exists.');
        set(a.ids, { folderId: a.folder }); return a.ids.length;
      case 'set_favourite': set(a.ids, { favourite: a.favourite ?? a.on }); return null;
      case 'delete_items': a.ids.forEach((x: number) => world.trash.add(x)); return null;
      case 'restore_items': a.ids.forEach((x: number) => world.trash.delete(x)); return { there: world.items.filter((i) => a.ids.includes(i.id)).length, homeless: 0 };
      case 'import_undo': case 'copy_into': {
        if (cmd === 'copy_into') return world.copied;
        const items = a.ids.filter((x: number) => !world.trash.has(x));
        items.forEach((x: number) => world.trash.add(x));
        return { items, folders: a.folders };
      }
      case 'inspect_drop': return world.dropped;
      case 'trash_view': return { folders: world.trashFolders, items: [], totalItems: world.trashFolders.length, totalBytes: 5 };
      case 'trash_folder_items': return world.trashFolders.some((f) => f.id === a.id) ? world.items.filter((i) => i.folderId === a.id && !alive(i)).map((i) => ({ ...i, deletedAt: 9 })) : [];
      case 'store_items_once': return { items: a.groups.length, bytes: 4_000_000, left: 0, stopped: false };
      case 'start_import': return 77;
      case 'check_archive_password':
        if (world.passwords[a.path] !== undefined && world.passwords[a.path] !== a.password) throw new Error("That password doesn't open this archive.");
        return null;
      case 'convert_undo': case 'convert_redo':
        for (const s of a.swaps) {
          world.trash.delete(cmd === 'convert_undo' ? s.old : s.new);
          world.trash.add(cmd === 'convert_undo' ? s.new : s.old);
        }
        return a.swaps;
      case 'move_folders': for (const [id, p] of a.moves) world.folders.find((f) => f.id === id)!.parentId = p; return { done: a.moves.length, error: null };
      case 'create_folder': {
        const id = 1 + Math.max(0, ...world.folders.map((f) => f.id));
        world.folders.push(folder(id, a.name, a.parent));
        return id;
      }
      case 'delete_folder':
        goneFolders.push(...world.folders.filter((f) => f.id === a.id));
        world.folders = world.folders.filter((f) => f.id !== a.id);
        return 0;
      case 'restore_folder':
        world.folders.push(...goneFolders.filter((f) => f.id === a.id && !world.folders.includes(f)));
        return null;
      case 'free_copy': {
        const first = 1 + Math.max(...world.items.map((i) => i.id));
        const made = a.ids.map((id: number, k: number) => ({ ...world.items.find((i) => i.id === id)!, id: first + k, folderId: a.folder, copyOf: id }));
        world.items.push(...made);
        return made.map((i: Item) => i.id);
      }
      case 'delete_forever': world.items = world.items.filter((i) => !a.ids.includes(i.id)); return a.ids.length;
      case 'folders_protected': return world.protected;
      case 'tag_items': return a.tags.map((t: string) => {
        const fresh = a.ids.filter((id: number) => !tagged(t).items.includes(id));
        tagged(t).items.push(...fresh);
        return [t, fresh];
      });
      case 'untag_items': {
        const had = a.ids.filter((id: number) => world.tags[a.tag]?.items.includes(id));
        if (had.length) world.tags[a.tag].items = world.tags[a.tag].items.filter((id) => !had.includes(id));
        dropUnused();
        return had;
      }
      case 'tag_folder': { const fresh = a.tags.filter((t: string) => !tagged(t).folders.includes(a.folder)); for (const t of fresh) world.tags[t].folders.push(a.folder); return fresh; }
      case 'untag_folder':
        if (world.tags[a.tag]) world.tags[a.tag].folders = world.tags[a.tag].folders.filter((id) => id !== a.folder);
        dropUnused();
        return null;
      case 'set_tag_color': { const was = world.tags[a.name].color; world.tags[a.name].color = a.color; return was; }
      case 'tag_list': return Object.entries(world.tags).map(([name, x]) => ({ name, color: x.color, items: x.items.length, folders: x.folders.length }));
      case 'tags_of_items': {
        const own = Object.entries(world.tags).map(([name, x]) => ({ name, color: x.color, items: x.items.filter((id) => a.ids.includes(id)).length }));
        return { total: a.ids.length, own: own.filter((t) => t.items), inherited: [] };
      }
      case 'items_by_ids': return a.ids.map((id: number) => world.items.find((i) => i.id === id)).filter((i?: Item) => i && alive(i));
      case 'rename_many': for (const [id, name] of a.items) set([id], { name }); for (const [id, name] of a.folders) world.folders.find((f) => f.id === id)!.name = name; return null;
      case 'set_note': { const i = world.items.find((x) => x.id === a.id)!; const was = i.note; i.note = a.note || null; return was; }
      case 'library_stats': return {
        items: 1, bytes: 1, folders: 1, tags: 0, favourites: 0, neverViewed: 2, totalViews: 3, trashItems: 0, trashBytes: 0,
        byKind: [{ kind: 'video', items: 1, bytes: 1 }], byFolder: [], byMonth: [], mostViewed: [],
      };
      case 'storage_info': return { files: 1, totalBytes: 1, packFiles: 1, reclaimableBytes: 0, looseObjects: 0 };
      case 'get_state': return app;
      case 'faces_off_folders': case 'previews_off_folders': case 'faces_of_many': case 'free_copies_of': case 'suggest_folders': return [];
      default: return null;
    }
  };
  return structuredClone(answer()) as any;
};
export const app: any = structuredClone(mock.state);
app.session = { path: 'D:\\v', name: 'v', items: 10, folders: 3, needsNewPassword: false, hasPassword: true, encrypted: true, converting: null, restoredFromBackup: null };
app.config.todaysPick = false;
setPrefsConfig(app.config);
export { mockEmit };

interface Shown { view: LibView; covered: boolean }
let current: Shown;
let change: (s: Partial<Shown>) => void = () => {};
/** Screens the library asked for (the viewer…). */
export let went: any[] = [];
const nav: any = { app, go: (s: any) => went.push(s), refresh: async () => app };
const history = { back: () => false, forward: () => false, canBack: false, canForward: false };

function Host({ view }: { view: LibView }) {
  const [s, setS] = React.useState<Shown>({ view, covered: false });
  current = s;
  change = (p) => setS((x) => ({ ...x, ...p }));
  return (
    <>
      <Library nav={nav} view={s.view} setView={(v) => change({ view: v })} history={history} reveal={null} frozen={s.covered} covered={s.covered} />
      <MessageStack />
    </>
  );
}

let root: { unmount: () => void } | null = null;
/** Open the library at a view (after filling `world`). */
export async function openLibrary(view: LibView) {
  const host = page.doc.body.appendChild(page.doc.createElement('div'));
  const r = createRoot(host);
  root = r;
  r.render(<Host view={view} />);
  await loaded();
}
export async function goTo(view: LibView) {
  const before = calls('library_page').length;
  change({ view });
  await loaded(before);
}
export const goToSoon = (view: LibView) => change({ view });
export const cover = async (on: boolean) => {
  change({ covered: on });
  await sleep(30);
};
export const viewNow = () => current.view;
const loaded = (before = 0) => until(() => calls('library_page').length > before && !open && !loading(), 'the page loads');

/** Close it and empty the vault. */
export function closeLibrary() {
  root?.unmount();
  root = null;
  for (const c of [...page.doc.body.childNodes]) c.remove();
  page.under = page.active = null;
  went = [];
  undo.clearUndo();
  forgetVault();
  for (let id = 0; id < 500; id++) dismiss(id);
  Object.assign(world, { folders: [], items: [], log: [], wait: {}, fails: {}, protected: { favourites: 0, copies: 0, originals: 0, total: 0 }, tags: {}, ui: {}, passwords: {}, trashFolders: [],
    copied: { items: [], folders: [], error: null, cancelled: false }, dropped: { files: 1, folders: 0, archives: [], unsupported: 0 } });
  for (const s of [world.trash, world.leftOut]) s.clear();
}

// ---- looking and doing ----------------------------------------------------------------------
export const $ = (s: string): any => page.doc.querySelector(s);
export const $$ = (s: string): any[] => page.doc.querySelectorAll(s);
export const heading = () => $('.lib-head h1')?.textContent;
/** The problems said at the top right. */
export const problems = () => $$('.msg-problem .msg-text').map((e) => e.textContent).join(' · ');
export const loading = () => /loading…/.test($('.lib-head')?.textContent ?? '');
export const tiles = () => $$('[data-item]').map((e) => Number(e.dataset.item));
export const selected = () => $$('.tile.sel').map((e) => Number(e.dataset.item));
export const tile = (id: number) => $(`[data-item="${id}"]`);
export const key = async (k: string, o: Record<string, unknown> = {}) => {
  page.doc.activeElement.dispatchEvent(event('keydown', { key: k, ...o }));
  await settle();
};
export const click = async (e: any, o: Record<string, unknown> = {}) => {
  if (!e) throw new Error('nothing to click');
  for (const t of ['pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click']) e.dispatchEvent(event(t, o));
  await settle();
};
/** The button (or menu row) with this text. */
export const button = (text: string) => $$('button').find((b) => b.textContent.includes(text));
/** Press on `from`, move the pointer a little or onto `to`, let go. */
export const drag = async (from: any, to: any = from) => {
  from.dispatchEvent(event('pointerdown', { button: 0, buttons: 1, clientX: 100, clientY: 100 }));
  page.under = to;
  page.win.dispatchEvent(event('pointermove', { buttons: 1, clientX: 109, clientY: 103 }));
  const lit = $('.drop-over');
  page.win.dispatchEvent(event('pointerup', { clientX: 109, clientY: 103 }));
  page.under = null;
  await sleep(40);
  return lit;
};
