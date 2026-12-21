// Who gets the graphics card first: the depth of the picture on screen, its outline, then the neighbours.

import { afterEach, beforeEach, expect, it } from 'vitest';
import { applyDepthSetup, depthAhead, depthOf, forgetDepth, setDepthCompute } from './depth';
import { setSubjectCompute, setSubjectSetupForTests, subjectAhead, subjectOf } from './subject';

const map = () => ({ w: 1, h: 1, data: new Uint8Array([9]) });
const nap = (ms: number) => new Promise((r) => setTimeout(r, ms));
let order: string[];

beforeEach(() => {
  order = [];
  applyDepthSetup({ model: 'v2-small', side: 518, detail: 'standard' });
  setSubjectSetupForTests({ model: 'birefnet', side: 1024 });
  setDepthCompute(async (src, _s, urgent) => {
    order.push(`depth ${src}${urgent ? ' on screen' : ''}`);
    await nap(5);
    return map();
  });
  setSubjectCompute(async (src, _s, urgent) => {
    order.push(`outline ${src}${urgent ? ' on screen' : ''}`);
    await nap(20);
    return map();
  });
});
afterEach(() => {
  setDepthCompute(null);
  setSubjectCompute(null);
  forgetDepth();
  applyDepthSetup(null);
  setSubjectSetupForTests(null);
});

it('the outline waits for the depth of its picture, the neighbours for both', async () => {
  // The viewer opens: outlines are asked for first, and the picture itself once it has loaded.
  depthAhead(['here', 'next', 'previous'], 3);
  subjectAhead(['here', 'next', 'previous'], 3);
  const moves = depthOf('here', true);
  const lifts = moves.then(() => subjectOf('here', true));
  await moves;
  expect(order.filter((o) => o.startsWith('outline'))).toEqual([]);
  await lifts;
  expect(order[0]).toMatch(/^depth here/);
  expect(order.filter((o) => o.startsWith('outline'))[0]).toBe('outline here on screen');
  await Promise.all(['next', 'previous'].map((s) => subjectOf(s)));
  expect(order.filter((o) => o.startsWith('outline'))).toEqual(['outline here on screen', 'outline next', 'outline previous']);
});

it('going on: the new picture comes before what was wanted ahead', async () => {
  subjectAhead(['b', 'c', 'd'], 3);
  await nap(1); // (b's is on the card)
  const moves = depthOf('e', true);
  await moves.then(() => subjectOf('e', true));
  expect(order.slice(0, 3)).toEqual(['outline b', 'depth e on screen', 'outline e on screen']);
  await subjectOf('c');
});

it('an outline whose depth takes long does not hold up the one on screen', async () => {
  let come: () => void = () => {};
  setDepthCompute(async (src) => {
    if (src === 'slow') await new Promise<void>((r) => (come = r));
    return map();
  });
  depthAhead(['slow'], 1);
  subjectAhead(['slow'], 1);
  await nap(5);
  await subjectOf('ready', true); // (would never come while the queue waited for the other's depth)
  expect(order).toEqual(['outline ready on screen']);
  come();
  await subjectOf('slow');
});
