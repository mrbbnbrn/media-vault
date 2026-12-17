import { describe, expect, it } from 'vitest';
import type { ModelFit } from './api';
import { suggestInstead, timeText, type Choosable } from './modelfit';

const m = (id: string, p: Partial<Choosable> = {}): Choosable => ({ id, name: id, installed: true, problem: null, zip: `${id}.zip`, ...p });
const f = (model: string, fits: boolean, p: Partial<ModelFit> = {}): ModelFit => ({ model, needMb: fits ? 900 : 10_650, cardMb: 6860, fits, ...p });

describe('which 3D model suits this PC', () => {
  const list = [m('birefnet-lite'), m('birefnet-lite-fp16', { installed: false }), m('birefnet'), m('birefnet-fp16', { installed: false })];

  it('a model that fits (or was never measured) needs no advice', () => {
    expect(suggestInstead(list, [], 'birefnet')).toBeNull();
    expect(suggestInstead(list, [f('birefnet', true)], 'birefnet')).toBeNull();
  });

  it('too big: its half-precision twin first, to download when it isn’t there', () => {
    const s = suggestInstead(list, [f('birefnet', false)], 'birefnet');
    expect(s).toMatchObject({ id: 'birefnet-fp16', twin: true, installed: false, zip: 'birefnet-fp16.zip' });
    const have = list.map((x) => ({ ...x, installed: true }));
    expect(suggestInstead(have, [f('birefnet', false)], 'birefnet')).toMatchObject({ id: 'birefnet-fp16', installed: true });
  });

  it('the twin doesn’t fit either, or can’t run: another one that is known to fit', () => {
    const have = list.map((x) => ({ ...x, installed: true }));
    expect(suggestInstead(have, [f('birefnet', false), f('birefnet-fp16', false), f('birefnet-lite', true)], 'birefnet')).toMatchObject({ id: 'birefnet-lite', twin: false });
    const broken = have.map((x) => (x.id === 'birefnet-fp16' ? { ...x, problem: 'needs a graphics card' } : x));
    expect(suggestInstead(broken, [f('birefnet', false)], 'birefnet')?.id).toBe('birefnet-lite');
    expect(suggestInstead([m('only')], [f('only', false)], 'only')).toBeNull();
  });

  it('times as measured here', () => {
    expect(timeText(undefined)).toBe('');
    expect(timeText(f('a', true, { ms: 412 }))).toBe('Takes 0.4 s per picture here (graphics card)');
    expect(timeText(f('a', true, { ms: 24 }))).toBe('Takes 0.02 s per picture here (graphics card)');
    expect(timeText(f('a', true, { ms: null, cpuMs: 16_200 }))).toBe('Takes 16 s per picture here (processor)');
    expect(timeText(f('a', true, { ms: null, cpuMs: null }))).toBe('');
  });
});
