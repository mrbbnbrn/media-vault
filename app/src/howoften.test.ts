// The words for how often something comes up (howoften.ts).

import { expect, it } from 'vitest';
import { comesUp, ComesUp, howOften } from './howoften';

it('reads right with “never” too', () => {
  expect([comesUp(0, true), comesUp(0), comesUp(2, true), ComesUp(0), ComesUp(1)])
    .toEqual(['never come up', 'never comes up', 'come up twice as often', 'Never comes up', 'Comes up as usual']);
});

it('shows the small steps of a duel as a short number', () => {
  expect([howOften(2.1144), howOften(0.9999), howOften(0.0106), howOften(0.0001), howOften(10.5702)])
    .toEqual(['2.11× as often', 'as usual', '0.01× as often', '0.01× as often', '10.57× as often']);
});
