import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, dismiss, dropVaultMessages, messagesNow, say, shownOrder } from './messages';

beforeEach(() => messagesNow().slice().forEach((m) => dismiss(m.id)));

describe('messages with a button', () => {
  it('pressing the button closes the message first, then runs it once', () => {
    const run = vi.fn(() => expect(messagesNow()).toHaveLength(0));
    say('12 items arrived', 'done', { label: 'Open folder', run });
    const [m] = messagesNow();
    expect(m.actions?.[0].label).toBe('Open folder');
    act(m);
    expect(run).toHaveBeenCalledTimes(1);
    expect(messagesNow()).toEqual([]);
  });

  it('the same text again takes the newest button', () => {
    const first = vi.fn();
    const second = vi.fn();
    say('12 items arrived', 'done', { label: 'Open folder', run: first });
    say('12 items arrived', 'done', { label: 'Open folder', run: second });
    expect(messagesNow()).toHaveLength(1);
    act(messagesNow()[0]);
    expect(first).not.toHaveBeenCalled();
    expect(second).toHaveBeenCalledTimes(1);
  });

  it('locking takes away everything that leads into the vault, a plain problem stays', () => {
    say('Moved to Holiday');
    say('12 items arrived', 'done', { label: 'Open folder', run: () => {} });
    say('2 files didn’t arrive', 'problem', { label: 'Show which', run: () => {} });
    say('The library couldn’t be saved', 'problem');
    dropVaultMessages();
    expect(shownOrder([...messagesNow()]).map((m) => m.text)).toEqual(['The library couldn’t be saved']);
  });
});
