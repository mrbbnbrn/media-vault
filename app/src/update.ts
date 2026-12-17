// Settings → About → Updates: installing a zip downloaded by hand (update.rs).
// The backend looks into the zip, unpacks it next to the app, saves and locks
// the vault and ends the app; a copy of it swaps the files and starts the new
// version. Here: what is running, the words, and the message after the start.

import { useSyncExternalStore } from 'react';
import { api, onEvent, type UpdateInfo, type UpdateStatus } from './api';
import { beginJob, endJob, updateJob } from './jobs';
import { say } from './messages';
import { errText } from './text';

export interface UpdateState {
  phase: 'idle' | 'unpacking' | 'restarting';
  done: number;
  total: number;
}

let state: UpdateState = { phase: 'idle', done: 0, total: 0 };
const subs = new Set<() => void>();
const set = (p: Partial<UpdateState>) => {
  state = { ...state, ...p };
  subs.forEach((f) => f());
};

export function useUpdate(): UpdateState {
  return useSyncExternalStore(
    (f) => {
      subs.add(f);
      return () => subs.delete(f);
    },
    () => state,
  );
}

const JOB = 'update';
export const stopUpdate = () => void api.cancelTask('update').catch(() => {});

/** Install the zip at `path` (null: go back to the version before). Ends with the app closing, or with a message. */
export async function installUpdate(path: string | null): Promise<void> {
  if (state.phase !== 'idle') return;
  set({ phase: 'unpacking', done: 0, total: 0 });
  beginJob({ id: JOB, label: path === null ? 'Getting the version before ready' : 'Unpacking the update', long: true, unit: 'MB', cancel: stopUpdate, cancelLabel: 'Stop' });
  const off = onEvent<{ done: number; total: number }>('update-progress', (p) => {
    set(p);
    updateJob(JOB, { done: Math.round(p.done / 1e6), total: Math.ceil(p.total / 1e6), fraction: p.total ? p.done / p.total : undefined });
  });
  try {
    await api.updateInstall(path);
    endJob(JOB);
    set({ phase: 'restarting' });
    say('Media Vault closes now and starts again by itself.', 'note');
  } catch (e) {
    const why = errText(e);
    const stopped = why === 'Stopped.';
    endJob(JOB, { failed: !stopped, summary: stopped ? 'Update stopped' : undefined });
    set({ phase: 'idle' });
    if (stopped) say('Stopped. Nothing was installed.', 'note');
    else say(why, 'problem');
  } finally {
    void off.then((u) => u());
  }
}

/** Once after the start: what became of an update. */
export function tellUpdateNews() {
  api.updateNews().then((n) => {
    if (n) say(n.text, n.ok ? 'done' : 'problem');
  }, () => {});
}

// ---- words -------------------------------------------------------------------------------

/** From this build on, an older library that is put back is compared with the vault's files first (before: see README.txt). */
const SAFE_TO_GO_BACK = 117;

/** An older build that can't open a library of the newest form. */
function oldLibrary(build: number | null): string {
  const it = build == null ? 'That version' : `Build ${build}`;
  return `${it} can’t open vaults that this version has opened. They stay whole, and open again when you come back to this version. ` +
    (build != null && build >= SAFE_TO_GO_BACK
      ? 'To use such a vault with the older version, its library from before the update has to be put back by hand: README.txt in the app’s folder says how, and what is lost.'
      : 'Don’t put an older library back by hand for it: that version could remove files you added since.');
}

export interface UpdateWords {
  title: string;
  lead: string;
  /** Something to think about first. */
  warn: string | null;
  button: string;
  careful: boolean;
}

/** What the question says about a zip that was looked into. */
export function updateWords(i: UpdateInfo): UpdateWords {
  const yours = i.current == null ? '' : ` (you have ${i.current})`;
  if (i.step === 'parts') {
    return { title: 'Add this to Media Vault?', lead: `In this zip: ${i.what.join(', ')}.`, warn: null, button: 'Install and restart', careful: false };
  }
  const rest = i.what.filter((w) => w !== 'Media Vault');
  const also = rest.length ? ` It also brings: ${rest.join(', ')}.` : '';
  const warn = i.oldLibrary && i.step !== 'same' && i.step !== 'newer' ? oldLibrary(i.build) : null;
  if (i.step === 'older') {
    const what = i.build == null ? `This is an older version than yours (build ${i.current}).` : `This is build ${i.build}, older than yours (${i.current}).`;
    return { title: 'Install an older version?', lead: what + also, warn, button: 'Install the older version', careful: true };
  }
  const lead = i.step === 'same' ? `This is build ${i.build}, the one you have. Installing it again does no harm.`
    : i.build == null ? "The zip doesn't say which build it is." : `This is build ${i.build}${yours}.`;
  return { title: i.step === 'same' ? 'Install this build again?' : 'Install this version?', lead: lead + also, warn, button: 'Install and restart', careful: false };
}

/** The row for the version kept from before. */
export function previousWords(s: UpdateStatus): { title: string; desc: string; button: string; warn: string | null } | null {
  const p = s.previous;
  if (!p) return null;
  if (s.runsPrevious) {
    return {
      title: 'Use this version from now on',
      desc: 'You opened “MediaVault (previous).exe”, the version from before the last update. This puts it in the place of MediaVault.exe again.',
      button: 'Use this version…',
      warn: null,
    };
  }
  const newer = p.build != null && s.build != null && p.build > s.build;
  return {
    title: p.build == null ? 'Go back to the version before' : newer ? `Go to build ${p.build} again` : `Go back to build ${p.build}`,
    desc: 'The version from before the last update is kept in the app’s folder as “MediaVault (previous).exe”; the two change places. If a new version ever doesn’t open, start that file instead.',
    button: newer ? `Use build ${p.build}…` : 'Go back…',
    warn: p.oldLibrary && !newer ? oldLibrary(p.build) : null,
  };
}
