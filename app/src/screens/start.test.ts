// The start screen: another vault with the arrow keys, a password that belongs to another vault; and
// Settings → Security: checking the recovery words.

import { beforeEach, describe, expect, it, vi } from 'vitest';
import { event as fake, makePage, page } from '../testing/fakepage';

vi.setConfig({ testTimeout: 20_000 });
makePage();
const { createRoot } = await import('react-dom/client');
const { createElement } = await import('react');
const { api } = await import('../api');
const { mock } = await import('../apimock');
const { messagesNow, dismiss } = await import('../messages');
const { Start } = await import('./Start');
const { CheckWords } = await import('../components/CheckWords');

const event = (type: string, o: Record<string, unknown> = {}) => fake(type, o) as unknown as Event;
const says = (el: { textContent: string | null }, what: RegExp) => vi.waitFor(() => expect(el.textContent).toMatch(what), { timeout: 8000 });
type El = HTMLElement & { value: string };

function show(what: ReturnType<typeof createElement>) {
  const box = page.doc.createElement('div');
  page.doc.body.appendChild(box);
  const root = createRoot(box);
  root.render(what);
  return { box: box as HTMLElement, $: (q: string) => box.querySelector(q) as El, close: () => root.unmount() };
}
const type = (el: El, value: string) => {
  el.value = value;
  el.dispatchEvent(event('input', { bubbles: true }));
};

beforeEach(() => messagesNow().slice().forEach((m) => dismiss(m.id)));

describe('the start screen', () => {
  const vault = (path: string, more = {}) => ({ path, name: path.slice(3), status: 'ready', sizeBytes: 1, passwordless: false, ...more });
  it('changes the vault with the arrow keys, and says so when the password was another vault’s', async () => {
    const vaults = [vault('D:/Big'), vault('E:/Away', { status: 'missing' }), vault('D:/Small')];
    const went: string[] = [];
    const nav = { app: { ...mock.state, config: { ...mock.state.config, lastVault: 'D:/Big' }, vaults, unsaved: null }, go: (s: { name: string }) => went.push(s.name), refresh: async () => nav.app };
    const unlock = vi.spyOn(api, 'unlock').mockResolvedValue({ path: 'D:/Big', name: 'Big' } as never);
    const v = show(createElement(Start, { nav: nav as never }));
    await says(v.box, /Password/);
    expect(v.$('h1').textContent).toBe('Big');
    v.$('#pw').dispatchEvent(event('keydown', { key: 'ArrowDown', bubbles: true }));
    await vi.waitFor(() => expect(v.$('h1').textContent).toBe('Small'));
    type(v.$('#pw'), 'the big one’s');
    await vi.waitFor(() => expect(v.$('form button[type=submit]').hasAttribute('disabled')).toBe(false));
    v.$('form').dispatchEvent(event('submit', { bubbles: true, cancelable: true }));
    await vi.waitFor(() => expect(went).toEqual(['library']));
    expect(unlock.mock.calls[0].slice(0, 2)).toEqual(['D:/Small', 'the big one’s']);
    await vi.waitFor(() => expect(messagesNow().map((m) => m.text)).toEqual(['Opened “Big”: that is its password.']));
    v.close();
    unlock.mockRestore();
  });
});

describe('checking the recovery words', () => {
  it('says right or wrong, and nothing else', async () => {
    const answers = [false, true];
    const check = vi.spyOn(api, 'checkRecovery').mockImplementation(async () => answers.shift()!);
    const v = show(createElement(CheckWords));
    await says(v.box, /Check my words/);
    v.$('button').dispatchEvent(event('click', { bubbles: true }));
    await says(v.box, /0 \/ 24 words/);
    type(v.$('#checkwords'), Array.from({ length: 24 }, (_, i) => `${i + 1}. word`).join('\n'));
    await says(v.box, /24 \/ 24 words/);
    v.$('form').dispatchEvent(event('submit', { bubbles: true, cancelable: true }));
    await says(v.box, /Wrong: these words/);
    v.$('form').dispatchEvent(event('submit', { bubbles: true, cancelable: true }));
    await says(v.box, /Right: these words open this vault/);
    expect(v.$('#checkwords')).toBeNull();
    expect(check).toHaveBeenCalledTimes(2);
    v.close();
    check.mockRestore();
  });
});
