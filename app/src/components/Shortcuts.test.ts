import { expect, it } from 'vitest';
import { shortcuts } from './Shortcuts';

it('every key is in its part of the list once', () => {
  for (const { group, keys } of shortcuts(5, 30)) {
    // ("Shift + ← / →" is one entry: both arrows with Shift.)
    const all = keys.flatMap(([k]) => k.replace(/([←↑]) \/ ([→↓])/, '$1$2').split(/\s+\/\s+/));
    expect([group, all.filter((k, i) => all.indexOf(k) !== i)]).toEqual([group, []]);
  }
});
