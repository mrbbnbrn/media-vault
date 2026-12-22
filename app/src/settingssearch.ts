// Searching the settings: every setting's name and explanation, on every page and
// in the 3D settings window. The list (settingsindex.ts) is taken from the real
// pages by screens/Settings.test.tsx, so it can't go out of date unnoticed.

import type { SettingsPage } from './settingslink';
import { SETTINGS_INDEX } from './settingsindex';
import { fold } from './text';

export interface SettingEntry {
  page: SettingsPage;
  /** Its name, without the value some show after it ("Interface size · 100%"). */
  title: string;
  text: string;
  /** It is in the 3D settings window (Settings → AI & 3D opens it). */
  in3d?: boolean;
}

/** A setting's name as the list has it: without the value after " · ". */
export const plainTitle = (t: string) => t.split(' · ')[0].replace(/\s+/g, ' ').trim();

/** The settings whose name, explanation or page has every word of `q`: names first. */
export function findSettings(q: string, pageName: (p: SettingsPage) => string, list: SettingEntry[] = SETTINGS_INDEX): SettingEntry[] {
  const want = fold(q).split(/\s+/).filter(Boolean);
  if (!want.length) return [];
  const all = want.join(' ');
  const hits: { e: SettingEntry; rank: number }[] = [];
  for (const e of list) {
    const title = fold(e.title);
    const text = `${title} ${fold(e.text)} ${fold(pageName(e.page))}`;
    if (!want.every((w) => text.includes(w))) continue;
    const rank = title.startsWith(all) ? 0 : want.every((w) => title.includes(w)) ? 1 : want.some((w) => title.includes(w)) ? 2 : 3;
    hits.push({ e, rank });
  }
  return hits.sort((a, b) => a.rank - b.rank).map((h) => h.e);
}

/** What this vault is like, as far as it decides which settings are on the pages. */
export interface VaultNow {
  password: boolean;
  encrypted: boolean;
  /** The rows of "Free up space" and "Tidy storage" that are there now (null: not looked up yet). */
  rows: ReadonlySet<string> | null;
}
/** There only when a vault has something of it. */
const rowOf = (e: SettingEntry) => (e.page === 'space' && e.title !== 'Free up space') || (e.page === 'storage' && e.title === 'Tidy storage');
/** Most vaults never have these: not offered before it is known. */
const RARE = ['Tidy storage', 'Left over from smart search', 'Files without a place in the library'];
export const needsRows = (list: SettingEntry[]) => list.some(rowOf);
/** Is this setting on its page now? */
export function settingThere(e: SettingEntry, v: VaultNow): boolean {
  if (rowOf(e)) return v.rows ? v.rows.has(e.title) : !RARE.includes(e.title);
  if (e.page !== 'security') return true;
  if (e.title === 'Change password' || e.title === 'Turn the password off') return v.password && v.encrypted;
  return !['New recovery key', 'Check my recovery words'].includes(e.title) || v.encrypted;
}

const LAST = 'mv-settings-page';
/** The page Settings was last on (remembered on this computer; null: none yet, or one that is gone). */
export function lastPage(pages: readonly SettingsPage[]): SettingsPage | null {
  try {
    const p = localStorage.getItem(LAST) as SettingsPage | null;
    return p && pages.includes(p) ? p : null;
  } catch {
    return null;
  }
}
export function rememberPage(p: SettingsPage) {
  try {
    localStorage.setItem(LAST, p);
  } catch { /* opens on the first page next time */ }
}

/** The element of a setting on the page (or in the 3D settings window) that is there now. */
export function settingElement(e: SettingEntry, root: ParentNode = document): HTMLElement | null {
  const same = (el: Element | null | undefined) => !!el && plainTitle(el.textContent ?? '') === e.title;
  if (e.in3d) {
    return [...root.querySelectorAll<HTMLElement>('.modal .setting3d')].find((x) => same(x.querySelector('.check')) || same(x.previousElementSibling)) ?? null;
  }
  return [...root.querySelectorAll<HTMLElement>('.settings main .setting')].find((x) => same(x.querySelector('.title')))
    ?? [...root.querySelectorAll<HTMLElement>('.settings main h2, .settings main h3')].find(same) ?? null;
}

/** Brings a setting into view and marks it for a moment. It may take a moment to be there (a page that still loads). */
export function showSetting(e: SettingEntry): () => void {
  let tries = 0;
  const t = setInterval(() => {
    const el = settingElement(e);
    if (!el && ++tries < 25) return;
    clearInterval(t);
    if (!el) return;
    el.scrollIntoView({ block: 'center' });
    el.classList.add('setting-found');
    setTimeout(() => el.classList.remove('setting-found'), 2600);
  }, 60);
  return () => clearInterval(t);
}
