import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { event as fake, makePage } from './testing/fakepage';

makePage();
const { mock, mockEmit } = await import('./apimock');
const { setPrefsConfig } = await import('./prefs');
const { comboOf, isPanicKey, keyText, startPanicKey, tellPanicKey, watchPanicKey, whyNot } = await import('./panickey');
const { messagesNow, dismiss } = await import('./messages');
const { globalKey } = await import('./keylayers');
const { createRoot } = await import('react-dom/client');
const { createElement } = await import('react');
const { PanicKeyRow } = await import('./components/PanicKey');

const keys = (code: string, o: Partial<KeyboardEvent> = {}) => ({ ctrlKey: false, altKey: false, shiftKey: false, code, key: '', ...o }) as KeyboardEvent;
const config = (panicKey?: string) => setPrefsConfig({ ...mock.state.config, lock: { ...mock.state.config.lock, panicKey: panicKey as string } } as never);

const event = (type: string, o: Record<string, unknown> = {}) => fake(type, o) as unknown as Event;
const soon = () => new Promise<void>((r) => setTimeout(r, 20));
/** Until the page says it (a busy PC draws late). */
const says = (box: { textContent: string | null }, what: RegExp) => vi.waitFor(() => expect(box.textContent).toMatch(what), { timeout: 5000 });

describe('the panic key', () => {
  let state = { key: 'Ctrl+Shift+L', everywhere: true };
  const calls: string[] = [];
  const before = mock.call;
  beforeEach(() => {
    const kept = new Map<string, string>();
    vi.stubGlobal('localStorage', { getItem: (k: string) => kept.get(k) ?? null, setItem: (k: string, v: string) => void kept.set(k, v), removeItem: (k: string) => void kept.delete(k) });
    mock.call = (async (cmd: string, a: Record<string, unknown>) => {
      calls.push(cmd);
      return cmd === 'panic_key' ? state : cmd === 'panic_key_pressed' ? undefined : before(cmd, a);
    }) as typeof before;
    config();
  });
  afterEach(() => {
    mock.call = before;
    calls.length = 0;
    messagesNow().forEach((m) => dismiss(m.id));
    vi.unstubAllGlobals();
  });

  it('is read by the key itself, not by what it types', () => {
    expect(comboOf(keys('KeyL', { ctrlKey: true, shiftKey: true }))).toBe('Ctrl+Shift+L');
    // Another keyboard layout: what Windows calls the key counts.
    expect(comboOf(keys('KeyQ', { ctrlKey: true, altKey: true, shiftKey: true, keyCode: 70 }))).toBe('Ctrl+Alt+Shift+F');
    expect(comboOf(keys('F9', { ctrlKey: true, keyCode: 120 }))).toBe('Ctrl+F9');
    expect(comboOf(keys('ShiftLeft', { shiftKey: true, keyCode: 16 }))).toBeNull();
    expect(keyText('Ctrl+Shift+L')).toBe('Ctrl + Shift + L');
  });

  // (The same list as in panickey.rs: what the window lets through must be taken there too.)
  it('can only be a combination nothing else needs', () => {
    for (const k of ['Ctrl+Shift+L', 'Ctrl+Alt+Shift+9', 'Alt+Shift+A', 'Ctrl+F8', 'Alt+F11', 'Ctrl+Alt+F1', 'Ctrl+Shift+F4']) expect(whyNot(k), k).toBeNull();
    for (const k of ['', 'L', 'Ctrl+L', 'Shift+L', 'Ctrl+Alt+Q', 'Ctrl+Shift+T', 'Ctrl+Shift+Z', 'Alt+F4', 'Ctrl+F4', 'F8', 'Shift+F8', 'Ctrl+F12', 'Ctrl+F0', 'Ctrl+Shift+Ç', 'Ctrl+Shift+Tab']) expect(whyNot(k), k).toBeTruthy();
  });

  it('works in the window too, with the keys that were chosen', async () => {
    const off = startPanicKey();
    const press = (e: KeyboardEvent) => window.dispatchEvent(event('keydown', { ctrlKey: e.ctrlKey, altKey: e.altKey, shiftKey: e.shiftKey, code: e.code, key: 'x' }));
    const usual = keys('KeyL', { ctrlKey: true, shiftKey: true });
    press(usual);
    await soon();
    expect(calls).toEqual(['panic_key_pressed']);
    config('Alt+Shift+K');
    press(usual);
    await soon();
    expect(calls.length).toBe(1);
    const mine = keys('KeyK', { altKey: true, shiftKey: true });
    expect([isPanicKey(mine), globalKey(mine), globalKey(usual)]).toEqual([true, true, false]);
    press(mine);
    await soon();
    expect(calls.length).toBe(2);
    off();
    press(mine);
    await soon();
    expect(calls.length).toBe(2);
  });

  it('can be changed in the settings', async () => {
    state = { key: 'Ctrl+Shift+L', everywhere: false };
    const box = document.createElement('div');
    document.body.appendChild(box);
    const chosen: string[] = [];
    const root = createRoot(box);
    root.render(createElement(PanicKeyRow, { value: 'Ctrl+Shift+L', onChange: (k: string) => chosen.push(k) }));
    await says(box, /Another program on this PC uses Ctrl \+ Shift \+ L/);
    box.querySelector('button')!.dispatchEvent(event('click', { bubbles: true }));
    await says(box, /Press the new keys/);
    await soon(); // (the row listens once it is drawn)
    const press = (o: Record<string, unknown>) => window.dispatchEvent(event('keydown', { ctrlKey: true, altKey: false, shiftKey: false, ...o }));
    press({ code: 'KeyC', key: 'c' });
    await says(box, /Hold two of Ctrl, Alt and Shift/);
    expect(chosen).toEqual([]);
    press({ code: 'KeyK', key: 'K', shiftKey: true });
    expect(chosen).toEqual(['Ctrl+Shift+K']);
    await says(box, /Another program/);
    await soon();
    // Done: keys do what they did before.
    press({ code: 'KeyJ', key: 'J', shiftKey: true });
    expect(chosen.length).toBe(1);
    root.unmount();
  });

  it('says once that another program has it', async () => {
    state = { key: 'Ctrl+Shift+L', everywhere: false };
    await tellPanicKey();
    await tellPanicKey();
    expect(messagesNow().map((m) => m.text)).toEqual([expect.stringMatching(/^Another program on this PC uses Ctrl \+ Shift \+ L, /)]);
    // It works again: the next time it is taken is said again.
    state = { key: 'Ctrl+Shift+L', everywhere: true };
    await tellPanicKey();
    state = { key: 'Ctrl+Shift+L', everywhere: false };
    await tellPanicKey();
    expect(messagesNow().length).toBeGreaterThan(0);
    const seen: boolean[] = [];
    const off = watchPanicKey((s) => seen.push(s.everywhere));
    await soon();
    mockEmit('panic-key', { key: 'Ctrl+Shift+L', everywhere: true });
    expect(seen).toEqual([false, true]);
    off();
  });
});
