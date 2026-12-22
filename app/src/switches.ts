// Small things this window remembers by itself: how wide the mini player is, the last Settings page, a
// note that was read… They used to be in the web engine's own store (localStorage), which is empty at every
// start when the engine keeps nothing on the disk (Settings → Security). So the app keeps them, in its
// settings file (config.rs `remembered`, never anything about a vault); what the old store has is taken
// over the first time. In a plain browser (the preview) it stays with localStorage.

/** All of them. (config.rs REMEMBERED has the same list and takes no others.) */
export const SWITCHES = [
  'mv-3d-starts',
  'viewerInfoOpen',
  'mv.mini',
  'mv-museum-quality',
  'mv.phoneTransferNoteSeen',
  'mv-f-is-favourite',
  'mv-prep-inuse',
  'mv-prep-outlines',
  'mv-half-size-seen',
  'mv-audio-volume',
  'mv-panic-key-told',
  'multiscreen.applyToAll',
  'mv-upscale-model',
  'mv-3d-speeds',
  'mv-settings-page',
] as const;

const WAIT_MS = 300;

/** What the app has. null: not asked (the preview, tests): localStorage. "" stands for "taken away". */
let kept: Record<string, string> | null = null;
let send: ((values: Record<string, string>) => Promise<unknown>) | null = null;
let unsent: Record<string, string> = {};
let timer: ReturnType<typeof setTimeout> | null = null;

/** What the web engine's own store says (null: nothing, or there is no such store). */
export function oldSwitch(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

/** Once, when the settings are here: `values` as the app keeps them, and how to keep more. */
export function startSwitches(values: Record<string, string> | undefined, keep: (values: Record<string, string>) => Promise<unknown>) {
  if (kept) return;
  kept = { ...values };
  send = keep;
  for (const key of SWITCHES) {
    if (key in kept) continue;
    const old = oldSwitch(key);
    if (old) setSwitch(key, old);
  }
  if (typeof window !== 'undefined') for (const e of ['blur', 'pagehide']) window.addEventListener(e, flushSwitches);
}

export function getSwitch(key: string): string | null {
  return kept ? kept[key] || null : oldSwitch(key);
}

/** `now`: on the disk at once (it has to be there after a crash). */
export function setSwitch(key: string, value: string, now = false) {
  if (!kept) return localStorage.setItem(key, value);
  if (kept[key] === value) return;
  kept[key] = value;
  unsent[key] = value;
  if (now) flushSwitches();
  else timer ??= setTimeout(flushSwitches, WAIT_MS);
}

export function dropSwitch(key: string) {
  if (!kept) return localStorage.removeItem(key);
  if (getSwitch(key) != null) setSwitch(key, '', true);
}

/** Write what is waiting to be written now. */
export function flushSwitches() {
  if (timer) clearTimeout(timer);
  timer = null;
  const values = unsent;
  if (!send || !Object.keys(values).length) return;
  unsent = {};
  // (Not written: with the next change.)
  send(values).catch(() => { unsent = { ...values, ...unsent }; });
}

/** Tests: as after a new start of the window. */
export function forgetSwitches() {
  if (timer) clearTimeout(timer);
  kept = send = timer = null;
  unsent = {};
}
