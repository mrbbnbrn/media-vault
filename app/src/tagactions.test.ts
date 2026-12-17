// Typed tags, and which ones are offered for them (tagactions.ts).

import { describe, expect, it } from 'vitest';
import { splitTags, tagOptions } from './tagactions';

const all = ['sunset', 'Sun', 'black sun', 'İzmir', 'sea'].map((name) => ({ name }));
const none = new Set<string>();
const names = (typed: string, has = none) => tagOptions(all, typed, has).map((o) => (o.fresh ? `+${o.name}` : o.name));

describe('typed tags', () => {
  it('are kept like the library keeps them: no #, single spaces, each once', () => {
    expect(splitTags(' #sun,  sea   side ,, Sun,##x')).toEqual(['sun', 'sea side', 'x']);
    expect(splitTags(' , # ')).toEqual([]);
  });
  it('the tag called that comes first, then names that start with it, then names with it, then a new one', () => {
    expect(names('sun')).toEqual(['Sun', 'sunset', 'black sun']);
    expect(names('su')).toEqual(['sunset', 'Sun', 'black sun', '+su']);
    expect(names('izmir')).toEqual(['İzmir', '+izmir']);
    expect(names('#forest')).toEqual(['+forest']);
  });
  it('what everything has already isn’t offered, and never made twice', () => {
    expect(names('sun', new Set(['sun']))).toEqual(['sunset', 'black sun']);
    expect(names('sea', new Set(['sea']))).toEqual([]);
  });
  it('nothing typed, or several at once: nothing to choose from', () => {
    expect([names(''), names('a, b')]).toEqual([[], []]);
  });
});
