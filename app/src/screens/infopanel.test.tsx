// The viewer's info panel (components/InfoPanel.tsx): what is changed in it goes to the right item.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { $, $$, calls, click, closeLibrary, item, undo, until, world } from '../testing/libraryworld';
import { event, page } from '../testing/fakepage';
import type { PlayItem } from '../media';

const React = await import('react');
const { createRoot } = await import('react-dom/client');
const { InfoPanel } = await import('../components/InfoPanel');
vi.setConfig({ testTimeout: 40_000 });

beforeEach(() => {
  world.items = [item(11, null, { note: 'the old pier' }), item(12, null)];
  world.tags = { sea: { color: '#123456', items: [11], folders: [] }, sun: { color: null, items: [12], folders: [] } };
});
let root: { unmount: () => void } | null = null;
afterEach(async () => {
  root?.unmount();
  root = null;
  await new Promise((r) => setTimeout(r, 20)); // (a note saved on leaving belongs to this test)
  closeLibrary();
});

let goTo: (id: number) => void;
let typing = false;
function Panel() {
  const [id, setId] = React.useState(11);
  const [reload, setReload] = React.useState(0);
  goTo = setId;
  const changed = () => setReload((n) => n + 1);
  return (
    <InfoPanel item={{ key: `v${id}`, itemId: id, name: `item ${id}.jpg`, kind: 'image', favourite: false } as unknown as PlayItem} natural={null} playedSeconds={0} reload={reload}
      onClose={() => {}} edit={{
        onFavourite: () => {}, onWeight: () => {}, onChanged: changed, onTyping: (on) => { typing = on; },
        onStep: (d) => setId((x) => x + d), onUndo: () => void undo.undoLast().then(changed), onRedo: () => void undo.redoLast().then(changed),
      }} />
  );
}
const open = async () => {
  const r = createRoot(page.doc.body.appendChild(page.doc.createElement('div')));
  root = r;
  r.render(<Panel />);
  await until(() => note() && chips().length);
};
const note = () => $('textarea');
const tag = () => $('input.info-tag');
const chips = () => $$('.info-tags .chip').map((e) => e.textContent.trim());
const write = (box: any, text: string) => {
  box.focus();
  box.dispatchEvent(event('focusin'));
  box.value = text;
  box.dispatchEvent(event('input'));
};
const press = (box: any, key: string, o = {}) => box.dispatchEvent(event('keydown', { key, ...o }));
const noteOf = (id: number) => world.items.find((i) => i.id === id)!.note;

describe('the info panel', () => {
  it('a note typed and not finished when the next item shows stays with the item it was typed for', async () => {
    await open();
    expect(note().value).toBe('the old pier');
    write(note(), 'the new pier');
    goTo(12);
    await until(() => calls('set_note').length && note()?.value === '');
    expect([noteOf(11), noteOf(12)]).toEqual(['the new pier', null]);
    await undo.undoLast();
    expect(noteOf(11)).toBe('the old pier');
  });

  it('a note left as it was is not saved again', async () => {
    await open();
    write(note(), 'the old pier ');
    goTo(12);
    await until(() => note()?.value === '');
    expect(calls('set_note')).toEqual([]);
  });

  it('a note that can’t be saved says so, and is still in its box', async () => {
    world.fails.set_note = 'the disk is full';
    await open();
    write(note(), 'the new pier');
    note().dispatchEvent(event('focusout'));
    const { messagesNow } = await import('../messages');
    await until(() => messagesNow().some((m) => m.kind === 'problem' && m.text.includes('the disk is full')));
    expect(note().value).toBe('the new pier');
    world.fails = {};
    note().dispatchEvent(event('focusout'));
    await until(() => noteOf(11) === 'the new pier');
  });

  it('a note is saved shortly after you stop typing, and is one step for Ctrl+Z', async () => {
    await open();
    write(note(), 'the new');
    await until(() => noteOf(11) === 'the new');
    expect(undo.peekUndo()).toBeNull();
    write(note(), 'the new pier ');
    await until(() => noteOf(11) === 'the new pier');
    expect(note().value).toBe('the new pier '); // (nothing changes under your hands)
    note().dispatchEvent(event('focusout'));
    await until(() => undo.peekUndo());
    await undo.undoLast();
    expect([noteOf(11), undo.peekUndo()]).toEqual(['the old pier', null]);
  });

  it('the vault locks while a note is being typed: kept when the window locks it, and the lock screen never names the item', async () => {
    const { lockVault } = await import('../locking');
    const { dropVaultMessages, messagesNow } = await import('../messages');
    const { forgetVault } = await import('../vaultclosed');
    await open();
    write(note(), 'half a sentence');
    await new Promise((r) => setTimeout(r, 30));
    void lockVault().catch(() => {});
    await new Promise((r) => setTimeout(r, 200)); // (well before it would be saved by itself)
    expect(noteOf(11)).toBe('half a sentence');
    write(note(), 'half a sentence more');
    // (What App does when it hears of a lock.)
    world.fails.set_note = 'The vault is locked.';
    dropVaultMessages();
    forgetVault();
    root!.unmount();
    root = null;
    await new Promise((r) => setTimeout(r, 1200));
    expect(messagesNow().map((m) => m.text)).toEqual([]);
  });

  it('“Comes up” left without a choice: ← / → go to the next item, they don’t change it', async () => {
    await open();
    const list = $('select');
    list.focus();
    list.dispatchEvent(event('focusin'));
    const e = event('keydown', { key: 'ArrowRight' });
    list.dispatchEvent(e);
    await until(() => note()?.value === '');
    expect([e.defaultPrevented, page.doc.activeElement === list]).toEqual([true, false]);
  });

  it('tags: × takes one off, Enter adds the marked one, Ctrl+Z in the empty box undoes it with its colour', async () => {
    await open();
    await click($$('button').find((b) => b.getAttribute('aria-label') === 'Take “sea” off'));
    await until(() => !world.tags.sea && !chips().includes('sea'));
    write(tag(), '');
    press(tag(), 'z', { ctrlKey: true });
    await until(() => chips().includes('sea'));
    expect(world.tags.sea).toEqual({ color: '#123456', items: [11], folders: [] });
    write(tag(), 'su');
    await until(() => chips().some((t) => t.includes('sun')), 'sun is offered');
    press(tag(), 'Enter');
    await until(() => world.tags.sun.items.includes(11));
  });

  it('← / → in the empty tag box go to the previous and next item, with text in it they don’t; what was typed goes away with its item', async () => {
    await open();
    write(tag(), 'su');
    press(tag(), 'ArrowRight');
    await until(() => true);
    expect(note().value).toBe('the old pier');
    write(tag(), '');
    press(tag(), 'ArrowRight');
    await until(() => note()?.value === '');
    expect(page.doc.activeElement).toBe(tag());
    expect(typing).toBe(true); // (the slideshow waits)
    write(tag(), 'half a ta');
    goTo(11);
    await until(() => note()?.value === 'the old pier');
    expect(tag().value).toBe('');
  });
});
