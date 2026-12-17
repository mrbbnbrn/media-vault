// After an import: once the new pictures are scanned for faces, offer
// "47 of these are Baran — put them in his folder?". Only offered; nothing
// moves unless you say so.

import { useSyncExternalStore } from 'react';
import { api, onEvent, type ImportReport, type SortOffers } from './api';
import { kickFaceScanner, onFaceProgress, onFaceScanDone } from './ml/facescan';
import { calmly } from './calm';
import { onVaultClosed } from './vaultclosed';

export type Offer = SortOffers['offers'][number];

/** Imports smaller than this aren't worth asking about. */
const MIN_IMPORT = 3;

let pending: number[] = [];
let offers: Offer[] = [];
const subs = new Set<() => void>();
// Nothing from this vault is offered in the next one.
onVaultClosed(() => {
  pending = [];
  offers = [];
  openSortAll(false);
  openUnreadable(null);
  emit();
});
const emit = () => {
  offers = [...offers];
  subs.forEach((s) => s());
};

export function useSortOffers(): Offer[] {
  return useSyncExternalStore(
    (cb) => {
      subs.add(cb);
      return () => subs.delete(cb);
    },
    () => offers,
  );
}

export function dismissOffer(folder: number) {
  offers = offers.filter((o) => o.folder !== folder);
  emit();
}

let checking = false;
async function check() {
  if (checking || !pending.length) return;
  checking = true;
  try {
    const r = await api.facesSortOffers(pending);
    if (r.waiting === 0) {
      pending = [];
      if (r.offers.length) {
        offers = [...offers.filter((o) => !r.offers.some((n) => n.folder === o.folder)), ...r.offers];
        emit();
      }
    }
  } catch {
    // Locked or closed: forget it.
    pending = [];
  } finally {
    checking = false;
  }
}

/** Start watching imports (returns a stop function). */
export function watchImports(): () => void {
  const off = onEvent<ImportReport>('import-done', async (r) => {
    if (r.cancelled || r.imported < MIN_IMPORT) return;
    const since = Math.floor(Date.now() / 1000 - r.seconds - 10);
    const ids = await api.facesAfterImport(since).catch(() => [] as number[]);
    if (!ids.length) return;
    pending = [...new Set([...pending, ...ids])];
    kickFaceScanner();
  });
  let t: ReturnType<typeof setTimeout> | null = null;
  // Asked now and then while the scan goes on, and when it is done.
  const look = (ms: number) => {
    if (!pending.length || t) return;
    t = setTimeout(() => {
      t = null;
      calmly('face-sort-offer', () => void check());
    }, ms);
  };
  const offProgress = onFaceProgress(() => look(15_000));
  const offDone = onFaceScanDone(() => {
    if (t) clearTimeout(t);
    t = null;
    look(500);
  });
  return () => {
    off.then((u) => u());
    offProgress();
    offDone();
    if (t) clearTimeout(t);
    pending = [];
    offers = [];
    emit();
  };
}

// "Sort people into their folders…": the whole vault (People page, or the
// after-import card), or only some items / one folder (right-click on items or
// a folder, or inside a folder).

/** What to sort: chosen items or one folder with its subfolders; `label` names it in the window. */
export interface SortScope {
  ids?: number[];
  folder?: number;
  label: string;
}
let sortAllOpen = false;
let sortScope: SortScope | null = null;
const sortSubs = new Set<() => void>();
export function openSortAll(open = true, scope: SortScope | null = null) {
  sortAllOpen = open;
  sortScope = open ? scope : null;
  sortSubs.forEach((s) => s());
}
export function useSortAllOpen(): boolean {
  return useSyncExternalStore(
    (cb) => {
      sortSubs.add(cb);
      return () => sortSubs.delete(cb);
    },
    () => sortAllOpen,
  );
}
export function useSortScope(): SortScope | null {
  return useSyncExternalStore(
    (cb) => {
      sortSubs.add(cb);
      return () => sortSubs.delete(cb);
    },
    () => sortScope,
  );
}

// "Show what couldn't be read": the items a face scan couldn't open
// (components/FaceUnreadable.tsx), for one folder or everywhere.

export interface UnreadableScope {
  /** One folder with its subfolders; null = everywhere. */
  folder: number | null;
  /** Only of these items. */
  ids?: number[];
  label: string;
}
let unreadable: UnreadableScope | null = null;
const unreadableSubs = new Set<() => void>();
export function openUnreadable(scope: UnreadableScope | null) {
  unreadable = scope;
  unreadableSubs.forEach((s) => s());
}
export function useUnreadable(): UnreadableScope | null {
  return useSyncExternalStore(
    (cb) => {
      unreadableSubs.add(cb);
      return () => unreadableSubs.delete(cb);
    },
    () => unreadable,
  );
}

/** Browser preview / tests: show an offer. */
export function showOffer(o: Offer) {
  offers = [...offers, o];
  emit();
}
