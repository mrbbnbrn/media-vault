// The words for how often something comes up (howoften.ts).

import { expect, it } from 'vitest';
import { comesUp, ComesUp } from './howoften';

it('reads right with “never” too', () => {
  expect([comesUp(0, true), comesUp(0), comesUp(2, true), ComesUp(0), ComesUp(1)])
    .toEqual(['never come up', 'never comes up', 'come up twice as often', 'Never comes up', 'Comes up as usual']);
});
