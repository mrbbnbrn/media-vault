// Opening the discovery river from the library, and the viewer over it.
// A picture opened from the river shows in the viewer right here, on top of
// the river, which holds still underneath: closing the viewer carries on
// exactly where it was. What was deleted or turned there leaves the river or
// comes back with its new picture (overviewer.ts); "Show in its folder" closes the
// river and leaves a way back.

import { errText } from '../../text';
import { ErrorBoundary } from '../ErrorBoundary';
import { lazy, Suspense, useEffect, useMemo, useSyncExternalStore } from 'react';
import { api, onLocked, previewUrl, tinyUrl, type FolderCard, type Item } from '../../api';
import { setPreviewCover } from '../../previewgate';
import { fromItem, noteItemsChanged } from '../../media';
import { addresses, lookAgain, NO_CHANGES, notNever, type Changes } from '../../overviewer';
import { useShowing } from '../../showing';
import { pushUndo } from '../../undo';
import { useSeen } from '../useSeen';
import { WayBack } from '../WayBack';
import type { Nav } from '../../App';
import { Viewer } from '../../screens/Viewer';
import type { RiverItem } from './engine';
import { onVaultClosed } from '../../vaultclosed';

const River = lazy(() => import('./River'));

interface Session {
  title: string;
  kicker: string;
  items: Item[];
  /** The same items as the river sees them (made once). */
  drifting: RiverItem[];
  /** The viewer is open over the river, on this item. */
  viewing: number | null;
  /** Faces river: the photos the viewer steps through (else `items`). */
  viewList: Item[] | null;
  /** What the viewer deleted or turned here, and which ones it was the last time. */
  changes: Changes;
  changed: ReadonlySet<number>;
}

let session: Session | null = null;
/** Left for a folder ("Show in its folder"): the way back to it. */
let left: Session | null = null;
/** What the host draws from (one object per change, so the store's readers see it). */
let snap: { session: Session | null; left: Session | null } = { session: null, left: null };
const listeners = new Set<() => void>();
const set = (s: Session | null) => {
  session = s;
  if (s) left = null;
  tell();
};
/** Closes the river and keeps it for the way back (`null`: forgets the way back). */
const leave = (s: Session | null) => {
  left = s;
  session = null;
  tell();
};
const tell = () => {
  snap = { session, left };
  listeners.forEach((l) => l());
};
let lockHooked = false;

/** True while the river is open (the library underneath leaves the keyboard alone). */
export const riverOpen = () => session !== null;

const visual = (i: Item) => (i.kind === 'image' || i.kind === 'gif' || i.kind === 'video') && i.deletedAt == null;
/** Videos need a thumbnail to show; pictures can use themselves. */
const drawable = (i: Item) => visual(i) && (i.kind !== 'video' || i.thumb === 'ok');

const toRiver = (i: Item): RiverItem => ({
  id: i.id, kind: i.kind as RiverItem['kind'], name: i.name, aspect: i.width && i.height ? i.width / i.height : null, preview: i.preview, thumb: i.thumb === 'ok',
  tiny: !!i.tiny, durationMs: i.durationMs,
});

// Faces river: the photos behind the faces, looked up once per river (every item, as the vault river does).
let allItems: Promise<Map<number, Item>> | null = null;
onVaultClosed(() => {
  allItems = null;
});
async function photosOf(media: number[]): Promise<Item[]> {
  allItems ??= api.queryItems({}).then((l) => new Map(l.map((i) => [i.id, i])));
  try {
    const all = await allItems;
    return media.map((id) => all.get(id)).filter((i): i is Item => !!i && i.deletedAt == null);
  } catch (e) {
    allItems = null;
    throw e;
  }
}

/** Opens the river with these items (pictures, GIFs and videos only; weight 0 means never here too). */
export function openRiver(title: string, kicker: string, items: Item[], note?: (text: string) => void) {
  const list = notNever(items.filter(drawable));
  if (!list.length) {
    note?.('There are no pictures or videos for the river here yet.');
    return;
  }
  if (!lockHooked) {
    lockHooked = true;
    // Locking the vault closes the river.
    onLocked(() => leave(null)).catch(() => {});
  }
  allItems = null;
  set({ title, kicker, items: list, drifting: list.map(toRiver), viewing: null, viewList: null, changes: NO_CHANGES, changed: new Set() });
}

/** Everything in the vault, except folders left out of it (`surprise`: leftout.rs). */
export async function openVaultRiver(note?: (text: string) => void) {
  try {
    openRiver('The whole vault', 'Discovery river', await api.queryItems({ surprise: true }), note);
  } catch (e) {
    note?.(errText(e));
  }
}

/** A folder's river (everything inside it, except folders further in that are left out; a person: everyone tagged too). */
export async function openFolderRiver(f: FolderCard, note?: (text: string) => void) {
  try {
    const items = f.person ? await api.queryItems({ people: [f.id], surprise: true }) : await api.queryItems({ folder: f.id, recursive: true, surprise: true });
    openRiver(f.name, 'Discovery river', items, note);
  } catch (e) {
    note?.(errText(e));
  }
}

const sources = { ...addresses((id) => session?.changes.ver.get(id)), preview: previewUrl, tiny: tinyUrl };

/** F in the river: favourite, or not any more (undoable with Ctrl+Z in the library). */
async function favourite(id: number): Promise<string> {
  try {
    const it = await api.getItem(id);
    const on = !it.favourite;
    await api.setFavourite([id], on);
    const here = session?.items.find((x) => x.id === id);
    if (here) here.favourite = on;
    noteItemsChanged();
    const set = async (to: boolean) => {
      await api.setFavourite([id], to);
      noteItemsChanged();
    };
    pushUndo(on ? `Added “${it.name}” to favourites` : `Removed “${it.name}” from favourites`, () => set(!on), () => set(on));
    return on ? `♥ “${it.name}” is a favourite` : `“${it.name}” is no longer a favourite`;
  } catch (e) {
    return `Couldn't change the favourite: ${errText(e)}`;
  }
}

/** Rendered once by the library; shows the river while one is open. */
export function RiverHost({ nav, onShowFolder, onShowPerson, onOpenPerson }: {
  nav: Nav;
  /** Show this item in its folder in the library (the river has closed). */
  onShowFolder?: (it: Item) => void;
  onShowPerson?: (folderId: number) => void;
  onOpenPerson?: (folderId: number) => void;
}) {
  const now = useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => snap,
  );
  const s = now.session;
  const items = s?.viewList ?? s?.items;
  const changes = s?.changes;
  // (Made again when the viewer opens: hearts may have changed since.)
  const play = useMemo(() => (items ? items.filter((i) => !changes?.gone.has(i.id)).map(fromItem) : []), [items, changes, s?.viewing != null]); // eslint-disable-line react-hooks/exhaustive-deps
  // The library's grid previews rest while the river covers them (the river plays its own).
  const open = !!s;
  useEffect(() => {
    setPreviewCover('river', open);
    return () => setPreviewCover('river', false);
  }, [open]);
  const viewing = s?.viewing != null;
  useShowing(open && !viewing);
  const seen = useSeen(viewing);

  if (!s) {
    const back = now.left;
    return back && <WayBack label="Back to the river" onBack={() => set({ ...back, viewing: null, viewList: null })} onClose={() => leave(null)} />;
  }
  /** The viewer closes: what it deleted or turned is looked at again. */
  const closeViewer = () => {
    if (!session) return;
    const was = session;
    set({ ...was, viewing: null, viewList: null });
    const { ids, turned } = seen.take();
    void lookAgain(was.viewList ?? was.items, ids, turned, was.changes).then((r) => {
      // (Closed, or another river, meanwhile; or left for a folder: the river to come back to.)
      if (r && session?.items === was.items) set({ ...session, changes: r.changes, changed: r.changed });
      else if (r && !session && left?.items === was.items) leave({ ...left, changes: r.changes });
    });
  };
  /** Out of the river into the library, with a way back. */
  const out = (go: () => void) => {
    closeViewer();
    if (session) leave(session);
    go();
  };
  return (
    <Suspense fallback={<div className="river-wait" style={{ position: 'fixed', inset: 0, zIndex: 45, background: '#04080a' }} />}>
      <River
        title={s.title}
        kicker={s.kicker}
        items={s.drifting}
        sources={sources}
        covered={s.viewing != null}
        onClose={() => set(null)}
        gone={s.changes.gone}
        changed={s.changed}
        onFavourite={favourite}
        onOpen={(id) => {
          if (session) set({ ...session, viewing: id, viewList: null });
        }}
        onOpenPhoto={(media, all) => {
          photosOf(all).then((list) => {
            if (session && list.some((i) => i.id === media)) set({ ...session, viewing: media, viewList: list });
          }).catch(() => {});
        }}
        onMiniPhoto={nav.mini ? (media, all) => {
          photosOf(all).then((list) => {
            if (session && list.some((i) => i.id === media)) nav.mini?.({ items: list.map(fromItem), startKey: `v${media}`, title: s.title, auto: false });
          }).catch(() => {});
        } : undefined}
        onMini={nav.mini ? (id) => nav.mini?.({ items: play, startKey: `v${id}`, title: s.title, auto: false }) : undefined}
      />
      {s.viewing != null && (
        <div className="river-viewer">
          <ErrorBoundary name="the viewer" onError={closeViewer}>
            <Viewer nav={nav} items={play} startKey={`v${s.viewing}`} title={s.title} auto={false}
              onSeen={seen.note} overShow
              onShowFolder={onShowFolder ? (it) => {
                const id = it.itemId;
                if (id == null) return;
                // (Asked again: it may have been moved since the river was opened.)
                void api.getItem(id).then((fresh) => out(() => onShowFolder(fresh))).catch(() => {});
              } : undefined}
              onShowPerson={onShowPerson ? (id) => out(() => onShowPerson(id)) : undefined}
              onOpenPerson={onOpenPerson}
              onBack={closeViewer} />
          </ErrorBoundary>
        </div>
      )}
    </Suspense>
  );
}

/** Three gentle waves (the sidebar's "Discovery river"). */
export const RiverIcon = ({ size = 14 }: { size?: number }) => (
  <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={2} strokeLinecap="round" strokeLinejoin="round" aria-hidden>
    <path d="M3 7c2-1.6 4-1.6 6 0s4 1.6 6 0 4-1.6 6 0" />
    <path d="M3 12c2-1.6 4-1.6 6 0s4 1.6 6 0 4-1.6 6 0" />
    <path d="M3 17c2-1.6 4-1.6 6 0s4 1.6 6 0 4-1.6 6 0" />
  </svg>
);
