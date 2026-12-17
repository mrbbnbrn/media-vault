// Multi-screen comes back as it was: the last set-up (layout, what each panel
// shows and how it plays) is kept per vault, in the vault's encrypted settings,
// since it names folders, tags and files. With none, it starts with the page of
// the library you came from.

import { api, type FolderCard } from './api';
import type { LayoutSettings, Source } from './screens/MultiScreen';
import type { LibView } from './screens/Library';
import { onVaultClosed } from './vaultclosed';

const KEY = 'multiscreen';
/** Saved this long after the last change (ms), and when you leave. */
const SOON_MS = 1500;
/** The vault keeps at most 512 KB per entry; long lists of dropped files are left out before that. */
const MOST = 300_000;

let timer: ReturnType<typeof setTimeout> | null = null;
let next: LayoutSettings | null = null;

/** What a page of the library shows, as a source for a panel (null: nothing a panel can play by itself). */
export function sourceOf(view: LibView | undefined, folders: Pick<FolderCard, 'id' | 'name'>[]): Source | null {
  // (A panel has no filter, and no search inside a folder: it would play other things than the page showed.)
  if (view?.filter) return null;
  switch (view?.kind) {
    case 'folder': {
      const f = folders.find((x) => x.id === view.id);
      return f ? { t: 'folder', id: f.id, name: f.name, recursive: true } : null;
    }
    case 'favourites': return { t: 'favourites' };
    case 'all': return { t: 'all' };
    case 'search': return view.within == null && view.tags.length && !view.names.length && !view.people.length ? { t: 'tags', tags: view.tags } : null;
    default: return null;
  }
}

/** A saved source today: the folder's name now; null when the folder is gone. */
function today(s: Source | null | undefined, folders: Pick<FolderCard, 'id' | 'name'>[]): Source | null {
  if (!s) return null;
  if (s.t !== 'folder') return s;
  const f = folders.find((x) => x.id === s.id);
  return f ? { ...s, name: f.name } : null;
}

export const hasSource = (s: LayoutSettings): boolean => s.panels.some((p) => p.source) || !!s.wall?.source;

/** A set-up with what was chosen meanwhile put over it: the layout, and what a panel or the wall plays. */
export function withPicks(s: LayoutSettings, layout: string | undefined, picks: ReadonlyMap<number | 'wall', Source>): LayoutSettings {
  const out: LayoutSettings = { ...s, ...(layout ? { layout } : {}), panels: [...s.panels] };
  for (const [at, source] of picks) {
    if (at === 'wall') out.wall = { count: 20, speed: 'normal', ...s.wall, source } as LayoutSettings['wall'];
    else {
      while (out.panels.length <= at) out.panels.push({ source: null, settings: {} } as unknown as LayoutSettings['panels'][number]);
      out.panels[at] = { ...out.panels[at], source };
    }
  }
  return out;
}

/** The last set-up of this vault (null: none yet). Panels whose folder is gone are empty. Throws when the vault can't say. */
export async function lastSetup(folders: Pick<FolderCard, 'id' | 'name'>[]): Promise<LayoutSettings | null> {
  const raw = await api.uiGet(KEY);
  try {
    const s = JSON.parse(raw ?? 'null') as LayoutSettings | null;
    if (!s || !Array.isArray(s.panels)) return null;
    return {
      ...s,
      panels: s.panels.map((p) => ({ ...p, source: today(p.source, folders) })),
      ...(s.wall ? { wall: { ...s.wall, source: today(s.wall.source, folders) } } : {}),
    };
  } catch {
    return null;
  }
}

function save() {
  if (timer) clearTimeout(timer);
  timer = null;
  const s = next;
  next = null;
  if (!s) return;
  let text = JSON.stringify(s);
  if (text.length > MOST) {
    const small = (x: Source | null) => (x?.t === 'local' && x.paths.length > 50 ? null : x);
    text = JSON.stringify({ ...s, panels: s.panels.map((p) => ({ ...p, source: small(p.source) })), ...(s.wall ? { wall: { ...s.wall, source: small(s.wall.source) } } : {}) });
  }
  api.uiSet(KEY, text).catch(() => {});
}

export function rememberSetup(s: LayoutSettings) {
  next = s;
  if (timer) clearTimeout(timer);
  timer = setTimeout(save, SOON_MS);
}

/** Leaving Multi-screen: now. */
export const keepSetup = () => save();

// Locked: what wasn't saved yet stays out of the next vault.
onVaultClosed(() => {
  if (timer) clearTimeout(timer);
  timer = null;
  next = null;
});
