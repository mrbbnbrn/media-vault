// Searching the settings: every setting's name and explanation, on every page and
// in the 3D settings window. The list (settingsindex.ts) is taken from the real
// pages by screens/Settings.test.tsx, so it can't go out of date unnoticed.

import { getSwitch, setSwitch } from './switches';
import type { SettingsPage } from './settingslink';
import { SETTINGS_INDEX } from './settingsindex';
import { fold } from './text';

export interface SettingEntry {
  page: SettingsPage;
  /** Its name, without the value some show after it ("Interface size · 100%"). */
  title: string;
  text: string;
  /** It is in the 3D settings window (Settings → AI & 3D opens it), on this tab. */
  in3d?: boolean;
  tab?: Tab3d;
}
export type Tab3d = 'motion' | 'subject' | 'edges' | 'focus' | 'wiggle' | 'models';

/** Other words people look for, by the setting's name (the test checks that each is still there). */
export const ALSO: Record<string, string> = {
  'Accent colour': 'theme highlight tint',
  Look: 'theme design style',
  Background: 'theme dark mode black colour',
  'Interface size': 'font text letters zoom scale bigger smaller',
  'Space between tiles': 'gap margin spacing grid thumbnails',
  'Tile corners': 'rounded radius thumbnails',
  'Scroll preview beside the scrollbar': 'minimap',
  'Folder panel width': 'sidebar size',
  'Top bar buttons': 'toolbar',
  "Show Today's pick": 'daily popup start',
  'Play videos and GIFs in the grid': 'autoplay auto play preview animate tiles',
  'Lightest video previews': 'quality performance slow stutter',
  'Show pictures at their true shape': 'crop layout masonry rows aspect ratio',
  'Smooth when zoomed in': 'pixel art sharp interpolation',
  'Soft colour glow behind pictures': 'ambient blur backdrop',
  'Arrow keys in videos': 'keyboard shortcut seek skip',
  'Play with sound': 'audio mute unmute silent volume',
  Volume: 'sound audio loud quiet',
  'Discovery river': 'speed flow layers faces',
  'Show the time to the next slide': 'slideshow autoplay timer ring',
  'Drag or click at the sides to move on': 'swipe navigation next previous',
  'Clean full screen': 'fullscreen F11',
  'Auto-lock': 'timeout time out',
  'Lock when the app is minimised': 'taskbar',
  'Panic key': 'keyboard shortcut hotkey boss hide',
  'Hide this window from screenshots and screen sharing': 'capture recording black privacy',
  'Remove camera info, location and dates from files I export or share': 'metadata exif gps privacy',
  'Library backups': 'restore recover undo go back',
  'Check for damage': 'verify repair corrupt integrity',
  'Export decrypted': 'backup save out copy',
  'Free up space': 'clean cleanup disk full delete size',
  'Second copy': 'backup restore drive disk mirror remind reminder update',
  'Phone transfer': 'wifi sync mobile android pair send',
  'Notify me when long jobs finish': 'notification alert',
  Updates: 'version install upgrade',
};
/** American spelling finds what is written the British way. */
const american = (t: string) => t.replace(/colour/g, 'color').replace(/centre/g, 'center').replace(/(minim|maxim|custom)is/g, '$1iz');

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
    const name = `${title} ${american(title)}`;
    const also = fold((!e.in3d && ALSO[e.title]) || '');
    const said = `${title} ${fold(e.text)} ${fold(pageName(e.page))}`;
    const text = `${said} ${american(said)} ${also}`;
    if (!want.every((w) => text.includes(w))) continue;
    const rank = title.startsWith(all) ? 0 : want.every((w) => name.includes(w)) ? 1 : want.some((w) => name.includes(w) || also.includes(w)) ? 2 : 3;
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
  /** A second copy is set up (null: not looked up yet). */
  second: boolean | null;
}
/** The second copy's settings are there only when there is one. */
const ofSecond = (e: SettingEntry) => e.page === 'second' && e.title !== 'Second copy';
export const needsSecond = (list: SettingEntry[]) => list.some(ofSecond);
/** There only when a vault has something of it. */
const rowOf = (e: SettingEntry) => (e.page === 'space' && e.title !== 'Free up space') || (e.page === 'storage' && e.title === 'Tidy storage');
/** Most vaults never have these: not offered before it is known. */
const RARE = ['Tidy storage', 'Left over from smart search', 'Files without a place in the library'];
export const needsRows = (list: SettingEntry[]) => list.some(rowOf);
/** Is this setting on its page now? */
export function settingThere(e: SettingEntry, v: VaultNow): boolean {
  if (rowOf(e)) return v.rows ? v.rows.has(e.title) : !RARE.includes(e.title);
  if (ofSecond(e)) return v.second === true;
  if (e.page !== 'security') return true;
  if (e.title === 'Change password' || e.title === 'Turn the password off') return v.password && v.encrypted;
  return !['New recovery key', 'Check my recovery words'].includes(e.title) || v.encrypted;
}

const LAST = 'mv-settings-page';
/** The page Settings was last on (remembered on this computer; null: none yet, or one that is gone). */
export function lastPage(pages: readonly SettingsPage[]): SettingsPage | null {
  try {
    const p = getSwitch(LAST) as SettingsPage | null;
    return p && pages.includes(p) ? p : null;
  } catch {
    return null;
  }
}
export function rememberPage(p: SettingsPage) {
  try {
    setSwitch(LAST, p);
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
