import { describe, expect, it } from 'vitest';
import { mergePeopleText } from './OrganizeDialogs';

describe('what merging does to people', () => {
  it('says what happens to their names before it happens', () => {
    expect(mergePeopleText(['Anna 2'], 'Anna', true)).toBe('Photos named Anna 2 will be named Anna (everywhere, not only in these folders).');
    expect(mergePeopleText(['Anna'], 'Family', false)).toContain('“Family” becomes a person folder');
    const two = mergePeopleText(['Anna', 'Bea', 'Carl'], 'Family', false);
    expect(two).toContain('Anna, Bea and Carl are different people');
    expect(two).toContain('their own folders stay');
  });
});
