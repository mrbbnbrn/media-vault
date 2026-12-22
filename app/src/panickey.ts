// The panic key (Settings → Security): which combination it is, which ones it
// can be (the same rules as panickey.rs), and pressing it in the app's own
// window. Windows gives a combination to one program only: when another one
// has it, it still works here, and that is said once.

import { api, onEvent, type PanicKeyState } from './api';
import { say } from './messages';
import { currentConfig, useAppConfig } from './prefs';
import { openSettings } from './settingslink';

export const USUAL_PANIC_KEY = 'Ctrl+Shift+L';

type Keys = Pick<KeyboardEvent, 'ctrlKey' | 'altKey' | 'shiftKey' | 'code'> & { keyCode?: number };

/** The key pressed, by its name in Windows: a letter, a number or F1–F24 (null: any other). */
function named(e: Keys): string | null {
  const n = e.keyCode ?? 0;
  if ((n >= 65 && n <= 90) || (n >= 48 && n <= 57)) return String.fromCharCode(n);
  if (n >= 112 && n <= 135) return `F${n - 111}`;
  return /^(?:Key|Digit)([A-Z0-9])$/.exec(e.code ?? '')?.[1] ?? /^F\d+$/.exec(e.code ?? '')?.[0] ?? null;
}

/** What is pressed, like "Ctrl+Shift+L" (null: no letter, number or F key yet). */
export function comboOf(e: Keys): string | null {
  const key = named(e);
  if (!key) return null;
  return [e.ctrlKey && 'Ctrl', e.altKey && 'Alt', e.shiftKey && 'Shift', key].filter(Boolean).join('+');
}

/** Why this can't be the panic key (null: it can). */
export function whyNot(combo: string): string | null {
  const parts = combo.split('+');
  const key = parts.pop() ?? '';
  const mods = parts.join('+');
  const f = /^F([1-9]\d?)$/.exec(key);
  if (f) {
    if (+f[1] > 11) return 'F12 and above belong to Windows. Use F1 to F11.';
    if (!/Ctrl|Alt/.test(mods)) return 'Hold Ctrl or Alt with it, so it is never pressed by accident.';
    return +f[1] === 4 && parts.length === 1 ? `${keyText(combo)} closes things in every program.` : null;
  }
  if (!/^[A-Z0-9]$/.test(key)) return 'Use a letter, a number or F1 to F11.';
  if (mods === 'Ctrl+Alt') return 'Ctrl + Alt writes characters like @ on many keyboards. Hold Shift too.';
  if (parts.length < 2) return 'Hold two of Ctrl, Alt and Shift with it, so no other program loses a shortcut.';
  if (['Ctrl+Shift+T', 'Ctrl+Shift+Z', 'Ctrl+Alt+Shift+T'].includes(combo)) return `${keyText(combo)} already does something in Media Vault.`;
  return null;
}

/** "Ctrl + Shift + L" */
export const keyText = (combo: string) => combo.split('+').join(' + ');

export const panicKeyNow = () => currentConfig()?.lock?.panicKey || USUAL_PANIC_KEY;

/** The same, drawn again when it changes. */
export const usePanicKey = () => useAppConfig()?.lock?.panicKey || USUAL_PANIC_KEY;

export const isPanicKey = (e: Keys) => comboOf(e) === panicKeyNow();

/** The key in the app's own window (a key that is Windows' to give never arrives here). Returns how to take it off. */
export function startPanicKey(): () => void {
  const onKey = (e: KeyboardEvent) => {
    if (!isPanicKey(e)) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    if (!e.repeat) void api.panicKeyPressed().catch(() => {});
  };
  window.addEventListener('keydown', onKey, true);
  return () => window.removeEventListener('keydown', onKey, true);
}

/** Follow whether the key works everywhere: `cb` now and at every change. */
export function watchPanicKey(cb: (s: PanicKeyState) => void): () => void {
  let live = true;
  api.panicKey().then((s) => live && s && cb(s)).catch(() => {});
  const off = onEvent<PanicKeyState>('panic-key', (s) => live && cb(s));
  return () => {
    live = false;
    void off.then((u) => u());
  };
}

const TOLD = 'mv-panic-key-told';

/** After a vault was opened: say once for each combination that another program has it. */
export async function tellPanicKey() {
  const s = await api.panicKey().catch(() => null);
  if (!s || typeof localStorage === 'undefined') return;
  if (s.everywhere) return void localStorage.removeItem(TOLD);
  if (localStorage.getItem(TOLD) === s.key) return;
  localStorage.setItem(TOLD, s.key);
  say(`Another program on this PC uses ${keyText(s.key)}, so the panic key only works while Media Vault is in front.`, 'note',
    { label: 'Choose other keys', run: () => openSettings('security') });
}
