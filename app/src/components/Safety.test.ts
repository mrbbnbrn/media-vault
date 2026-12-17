import { describe, expect, it } from 'vitest';
import { lastCheckText } from './Safety';

describe('the last check for damage', () => {
  const at = new Date(2030, 0, 2, 12, 30).getTime();
  it('says when, how much and what was found', () => {
    expect(lastCheckText(null)).toMatch(/not been checked/);
    expect(lastCheckText({ at, items: 1200, damaged: 0, whole: true })).toMatch(/2030.*no damage found/);
    expect(lastCheckText({ at, items: 1200, damaged: 2, whole: true })).toContain('2 damaged');
  });
  it('never calls a check whole that the drive ended', () => {
    const t = lastCheckText({ at, items: 10, damaged: 0, whole: false });
    expect(t).toContain('drive stopped answering');
    expect(t).not.toContain('no damage found');
  });
});
