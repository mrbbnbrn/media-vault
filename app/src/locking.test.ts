import { beforeEach, describe, expect, it, vi } from 'vitest';

const calls: boolean[] = [];
let answer: string | null = null;
vi.mock('./api', () => ({
  api: {
    lock: async (force = false) => {
      calls.push(force);
      return force ? null : answer;
    },
  },
}));

import { lockVault, setUnsavedAsker, straysText, troubleText, unsavedText } from './locking';

describe('an upgraded library whose old one can’t be kept', () => {
  it('says why, and that there are two ways on', () => {
    const t = troubleText({ since: 0, gone: false, ask: true, why: 'Nothing is saved yet, because …: The drive is nearly full.' });
    expect(t).toContain('nearly full');
    expect(t).toContain('go on without the old one');
    expect(t).not.toContain('Nothing has been saved since');
  });
});

describe('locking when the last changes cannot be saved', () => {
  beforeEach(() => {
    calls.length = 0;
    answer = null;
    setUnsavedAsker(null);
  });

  it('locks at once when everything can be saved', async () => {
    await lockVault();
    expect(calls).toEqual([false]);
  });

  it('asks first, and only "Lock anyway" locks', async () => {
    const asked: string[] = [];
    setUnsavedAsker((why) => asked.push(why));
    answer = 'The drive is full.';
    await lockVault();
    expect(asked).toEqual(['The drive is full.']);
    expect(calls).toEqual([false]);
    await lockVault(true);
    expect(calls).toEqual([false, true]);
    expect(asked).toHaveLength(1);
  });

  it('never leaves the vault open when nobody can ask', async () => {
    answer = 'The drive is full.';
    await lockVault();
    expect(calls).toEqual([false, true]);
  });
});

describe('what the window says', () => {
  it('names what was lost, with the time it began', () => {
    const at = new Date(2030, 0, 2, 12, 30).getTime();
    const u = { path: 'x', name: 'Photos', at, since: at - 10 * 60_000, why: 'The drive is full.' };
    expect(unsavedText(u)).toContain('between');
    expect(unsavedText({ ...u, since: at })).toContain('The last changes in “Photos”');
    expect(troubleText({ since: at, why: 'Full.', gone: false })).toContain('tried again by itself');
    expect(troubleText({ since: at, why: 'Full; your changes are kept while the app stays open.', gone: false })).not.toContain('tried again');
  });

  it('tells files without an item from items without a file', () => {
    expect(straysText({ count: 1, bytes: 2e6, missing: 0 })).toMatch(/^1 file .* belongs to no picture/);
    expect(straysText({ count: 3, bytes: 2e6, missing: 2 })).toMatch(/3 files .* belong .* The files of 2 items aren't/);
    expect(straysText({ count: 0, bytes: 0, missing: 0 })).toBe('');
  });
});
