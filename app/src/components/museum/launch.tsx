// Opening the museum from the library, and the viewer over it.
// Kept free of three.js: the museum itself is loaded only when opened.
//
// A picture opened from the museum shows in the viewer right here, on top of
// the museum, which stays loaded and holds still underneath: closing the
// viewer is instant and you stand exactly where you were. What was deleted there
// leaves its frame empty, a turned picture hangs the new way (overviewer.ts);
// "Show in its folder" closes the museum and leaves a way back.

import { errText } from '../../text';
import { ErrorBoundary } from '../ErrorBoundary';
import { lazy, Suspense, useMemo, useSyncExternalStore } from 'react';
import { api, onLocked, type FolderCard, type Item } from '../../api';
import { fromItem } from '../../media';
import { addresses, lookAgain, NO_CHANGES, type Changes } from '../../overviewer';
import { useShowing } from '../../showing';
import { useSeen } from '../useSeen';
import { WayBack } from '../WayBack';
import type { Nav } from '../../App';
import type { LibView } from '../../screens/Library';
import { Viewer } from '../../screens/Viewer';
import type { MuseumItem } from './layout';
import type { MuseumProps } from './Museum';

const Museum = lazy(() => import('./Museum'));

type MuseumResume = NonNullable<MuseumProps['resume']>;

interface Session {
  title: string;
  items: Item[];
  /** The same items as the museum sees them (made once, so the halls aren't rebuilt). */
  pieces: MuseumItem[];
  /** The viewer open over the museum, on this item. */
  viewing: number | null;
  /** The item the viewer ended on, to look at closely when it closes. */
  returnTo: { id: number; n: number } | null;
  /** What the viewer deleted or turned here, and which ones it was the last time. */
  changes: Changes;
  changed: ReadonlySet<number>;
  /** Where you stood, for the way back. */
  resume: MuseumResume | null;
}

let session: Session | null = null;
/** Left for a folder ("Show in its folder"): the way back to it. */
let left: Session | null = null;
/** What the host draws from (one object per change, so the store's readers see it). */
let snap: { session: Session | null; left: Session | null } = { session: null, left: null };
const listeners = new Set<() => void>();
const tell = () => {
  snap = { session, left };
  listeners.forEach((l) => l());
};
const set = (s: Session | null) => {
  session = s;
  if (s) left = null;
  tell();
};
/** Closes the museum and keeps it for the way back (`null`: forgets the way back). */
const leave = (s: Session | null) => {
  left = s;
  session = null;
  tell();
};
let lockHooked = false;

/** True while a museum is open (the library underneath leaves the keyboard alone). */
export const museumOpen = () => session !== null;

const visual = (i: Item) => i.kind === 'image' || i.kind === 'gif' || i.kind === 'video';

const toMuseum = (i: Item): MuseumItem => ({
  id: i.id, name: i.name, kind: i.kind as MuseumItem['kind'], width: i.width, height: i.height, favourite: i.favourite, weight: i.weight, takenAt: i.takenAt,
});

/** Opens a museum of these items (pictures, GIFs and videos only). */
export function openMuseum(title: string, items: Item[], note?: (text: string) => void) {
  const list = items.filter(visual);
  if (!list.length) {
    note?.('There are no pictures or videos to hang here.');
    return;
  }
  if (!lockHooked) {
    lockHooked = true;
    // Locking the vault closes the museum.
    onLocked(() => leave(null)).catch(() => {});
  }
  set({ title, items: list, pieces: list.map(toMuseum), viewing: null, returnTo: null, changes: NO_CHANGES, changed: new Set(), resume: null });
}

/** A folder's museum (everything inside it; a person: everyone tagged too). */
export async function openFolderMuseum(f: FolderCard, note?: (text: string) => void) {
  try {
    const items = f.person ? await api.queryItems({ people: [f.id] }) : await api.queryItems({ folder: f.id, recursive: true });
    openMuseum(f.name, items, note);
  } catch (e) {
    note?.(errText(e));
  }
}

const sources = addresses((id) => session?.changes.ver.get(id));

/** Rendered once by the library; shows the museum while one is open. */
export function MuseumHost({ nav, onShowFolder, onShowPerson, onOpenPerson }: {
  nav: Nav;
  view?: LibView;
  /** Show this item in its folder in the library (the museum has closed). */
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
  const items = s?.items;
  const changes = s?.changes;
  // (Made again when the viewer opens: hearts may have changed since.)
  const play = useMemo(() => (items ? items.filter((i) => !changes?.gone.has(i.id)).map(fromItem) : []), [items, changes, s?.viewing != null]); // eslint-disable-line react-hooks/exhaustive-deps
  const viewing = s?.viewing != null;
  useShowing(!!s && !viewing);
  const seen = useSeen(viewing);

  if (!s) {
    const back = now.left;
    return back && <WayBack label="Back to the museum" onBack={() => set({ ...back, viewing: null })} onClose={() => leave(null)} />;
  }
  /** The viewer closes (on `last`): what it deleted or turned is looked at again. */
  const closeViewer = (last: number | null) => {
    if (!session) return;
    const was = session;
    set({ ...was, viewing: null, returnTo: last != null ? { id: last, n: Date.now() } : was.returnTo });
    const { ids, turned } = seen.take();
    void lookAgain(was.items, ids, turned, was.changes).then((r) => {
      // (Closed, or another museum, meanwhile; or left for a folder: the museum to come back to.)
      if (r && session?.items === was.items) set({ ...session, changes: r.changes, changed: r.changed });
      else if (r && !session && left?.items === was.items) leave({ ...left, changes: r.changes });
    });
  };
  /** Out of the museum into the library, with a way back to where you stood. */
  const out = (go: () => void) => {
    closeViewer(null);
    if (session) leave({ ...session, returnTo: null });
    go();
  };
  return (
    <Suspense fallback={<div style={{ position: 'fixed', inset: 0, zIndex: 45, background: '#0b0705' }} />}>
      <Museum
        title={s.title}
        items={s.pieces}
        sources={sources}
        covered={s.viewing != null}
        returnTo={s.returnTo}
        onClose={() => set(null)}
        gone={s.changes.gone}
        changed={s.changed}
        resume={s.resume ?? undefined}
        onOpenItem={(id, at) => {
          // (An empty frame: it was deleted.)
          if (session && !session.changes.gone.has(id)) set({ ...session, viewing: id, resume: at });
        }}
      />
      {s.viewing != null && (
        <div className="museum-viewer">
          <ErrorBoundary name="the viewer" onError={() => closeViewer(null)}>
            <Viewer nav={nav} items={play} startKey={`v${s.viewing}`} title={s.title} auto={false}
              onSeen={seen.note} overShow
              onShowFolder={onShowFolder ? (it) => {
                const id = it.itemId;
                if (id == null) return;
                // (Asked again: it may have been moved since the museum was opened.)
                void api.getItem(id).then((fresh) => out(() => onShowFolder(fresh))).catch(() => {});
              } : undefined}
              onShowPerson={onShowPerson ? (id) => out(() => onShowPerson(id)) : undefined}
              onOpenPerson={onOpenPerson}
              onBack={(last) => closeViewer(last?.itemId ?? null)} />
          </ErrorBoundary>
        </div>
      )}
    </Suspense>
  );
}
