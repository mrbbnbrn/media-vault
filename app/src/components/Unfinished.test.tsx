// What stopped half way says so and offers to go on: the check for damage (Safety.tsx), and removing
// the encryption of a vault with a file that can't be read (EncryptionSection.tsx).

import { afterEach, describe, expect, it, vi } from 'vitest';
import { event, makePage, page } from '../testing/fakepage';
import type { Nav } from '../App';

vi.setConfig({ testTimeout: 40_000 });
makePage();
const { createRoot } = await import('react-dom/client');
const { api } = await import('../api');
const { mockEmit } = await import('../apimock');
const { CheckButtons } = await import('./Safety');
const { EncryptionSection } = await import('./EncryptionSection');
const { listenForEncryption } = await import('../encryptionjob');

async function until(what: () => unknown, say: string) {
  for (const end = Date.now() + 15_000; !what();) {
    if (Date.now() > end) throw new Error(`never happened: ${say}`);
    await new Promise((r) => setTimeout(r, 5));
  }
}
let root: ReturnType<typeof createRoot> | null = null;
const show = (what: React.ReactNode) => {
  root = createRoot(page.doc.body.appendChild(page.doc.createElement('div')));
  root.render(what);
};
/* eslint-disable @typescript-eslint/no-explicit-any */
const all = (): any[] => page.doc.querySelectorAll('button');
const buttons = (): string[] => all().map((b) => b.textContent);
const press = (text: string) => {
  const b = all().find((x) => x.textContent.includes(text));
  for (const t of ['pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click']) b.dispatchEvent(event(t));
};

afterEach(() => {
  root?.unmount();
  root = null;
  for (const c of [...page.doc.body.childNodes]) c.remove();
  vi.restoreAllMocks();
});

describe('a check for damage that was stopped', () => {
  it('goes on where it was, or starts again', async () => {
    vi.spyOn(api, 'checkLeft').mockResolvedValue({ at: 1, done: 620, total: 1000 });
    const check = vi.spyOn(api, 'checkDamage').mockResolvedValue();
    show(<CheckButtons />);
    await until(() => buttons().some((b) => b.includes('Go on (620 of')), 'Go on is offered');
    press('Go on');
    expect(check).toHaveBeenLastCalledWith(true);
    await until(() => buttons().includes('Stop'), 'it runs');
    mockEmit('check-done', { Err: 'stopped' });
    await until(() => buttons().includes('Start again'), 'it is over');
    press('Start again');
    expect(check).toHaveBeenLastCalledWith(false);
    mockEmit('check-done', { Err: 'stopped' });
  });
});

describe('removing the encryption with a damaged file', () => {
  const nav = { app: { minPasswordChars: 8, session: { encrypted: true, converting: 'plain', hasPassword: true } }, refresh: async () => {}, go: () => {} } as unknown as Nav;
  const blocked = () => mockEmit('encryption-done', {
    to: 'plain', ok: false, stopped: false, message: '1 file can’t be read.',
    left: { objects: ['ab'], items: [{ id: 7, name: 'beach.jpg', location: 'Trips', inTrash: false, problem: 'its encrypted data is damaged' }] },
  });

  it('names it, and deletes it only after asking', async () => {
    listenForEncryption(() => {});
    const go = vi.spyOn(api, 'encryptionContinue').mockResolvedValue(true);
    const back = vi.spyOn(api, 'encryptionBack').mockResolvedValue({} as never);
    show(<EncryptionSection nav={nav} />);
    blocked();
    await until(() => page.doc.body.textContent.includes('beach.jpg'), 'its name');
    press('Finish without it');
    await until(() => buttons().includes('Delete and finish'), 'the question');
    expect(go).not.toHaveBeenCalled();
    press('Delete and finish');
    await until(() => go.mock.calls.length, 'it goes on');
    expect(go).toHaveBeenCalledWith(['ab']);
    blocked();
    await until(() => buttons().includes('Keep the vault encrypted'), 'the way back');
    press('Keep the vault encrypted');
    expect(back).toHaveBeenCalled();
  });
});
