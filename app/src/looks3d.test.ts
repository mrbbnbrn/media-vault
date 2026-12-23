import { describe, expect, it } from 'vitest';
import { DEFAULT_VIEWER, type ViewerSettings } from './api';
import { behindOf, BEHIND, cameraOf, cameraSet, edgesOf, EDGES, KEYS_3D, lookNow, lookReset, lookSet, LOOKS_3D, MOVES, moveOf, myLook, on3d, set3d, shown3d, type Move3d } from './looks3d';

const with3d = (o: Partial<ViewerSettings>): ViewerSettings => ({ ...DEFAULT_VIEWER, ...o });

describe('the looks of the 3D menu', () => {
  it('a look sets everything, is known again, and says when something was changed since', () => {
    // From a state with everything the other way round.
    const messy = with3d({ depthMouse: true, depthBeat: true, depthBorder: true, depthSpeed: 4, depthLift: true, depthSharp: true });
    expect(lookNow(messy, true)).toBeNull();
    for (const l of LOOKS_3D) for (const fill of [true, false]) {
      const p = { ...messy, ...lookSet(messy, l.id, fill), depthLook: l.id };
      expect(lookNow(p, fill), l.id).toEqual({ id: l.id, name: l.name, changed: false });
      expect(on3d(p, false), l.id).toBe(true);
      expect(p.depthBeat).toBe(false);
      expect(p.depthFillSharp && !fill).toBeFalsy();
      expect(lookNow({ ...p, depthSpeed: 2.5 }, fill)?.changed).toBe(true);
    }
  });

  it('two looks never come out the same', () => {
    const all = LOOKS_3D.map((l) => JSON.stringify(lookSet(DEFAULT_VIEWER, l.id, true)));
    expect(new Set(all).size).toBe(LOOKS_3D.length);
  });

  it('your own look keeps every amount; a built-in one leaves the finer ones until it is reset', () => {
    const mine = with3d({ depthMouse: true, depthReact: 2, depthFocus: true, depthFocusBlur: 0.9 });
    const p = with3d({ depthLooks: [{ name: 'Mine', set: set3d(mine) }] });
    expect(lookSet(p, myLook('Mine'), true)).toEqual(set3d(mine));
    expect(lookSet(p, myLook('Gone'), true)).toBeNull();
    expect(lookSet(p, '', true)).toBeNull();
    expect(lookSet(p, 'portrait', true)).not.toHaveProperty('depthFocusBlur');
    expect(lookReset(p, 'portrait', true)).toMatchObject({ depthFocusBlur: 0.4, depthReact: 1, depthLift: true });
    // A settings file changed by hand: only 3D settings of the right kind are taken over.
    const odd = with3d({ depthLooks: [{ name: 'Odd', set: { depthLift: 'yes', panicKey: 'x', depthAmount: 2 } as never }] });
    const set = lookSet(odd, myLook('Odd'), true)!;
    expect(set).toMatchObject({ depthLift: false, depthAmount: 2 });
    expect(Object.keys(set).sort()).toEqual([...KEYS_3D].sort());
  });

  it('the choices that stand for several settings read back as they were set', () => {
    for (const m of Object.keys(MOVES) as Move3d[]) expect(moveOf(with3d({ depthAuto: true, depthMouse: true, depthWiggle: true, ...MOVES[m] })), m).toBe(m);
    expect(moveOf(with3d({ depthWiggle: true, depthAuto: true }), true)).toBe('self');
    for (const e of ['soft', 'outline', 'crisp'] as const) expect(edgesOf(with3d({ depthCrisp: true, depthEdges3d: true, ...EDGES[e] }))).toBe(e);
    for (const b of ['stretch', 'fill', 'fine'] as const) expect(behindOf(with3d(BEHIND[b]), true)).toBe(b);
    expect(behindOf(with3d(BEHIND.fine), false)).toBe('fill');
    for (const c of ['smart', 'orbit', 'random', 'shuffle'] as const) expect(cameraOf(with3d({ depthSmart: true, ...cameraSet(c) }))).toBe(c);
    expect(cameraOf(with3d({ depthSmart: true, depthShape: 'slide' }), true)).toBe('slide');
  });

  it('switched off, nothing in 3D is on and everything is kept; pointing at a motion shows it all the same', () => {
    const p = with3d({ ...lookSet(DEFAULT_VIEWER, 'portrait', true), depthMoving: true });
    expect(shown3d(p, null)).toBe(p);
    const off = shown3d({ ...p, depthOff: true }, null);
    expect(on3d({ ...p, depthOff: true }, false)).toBe(false);
    for (const k of KEYS_3D) if (typeof off[k] === 'boolean' && !['depthAutoAmount', 'depthFillSharp', 'depthSmart'].includes(k)) expect(off[k], k).toBe(false);
    expect(on3d(p, true)).toBe(true);
    expect(on3d({ ...p, depthMoving: false }, true)).toBe(false);
    expect(shown3d({ ...p, depthOff: true, depthMouse: true }, 'vertigo')).toMatchObject({ depthAuto: true, depthMouse: false, depthShape: 'vertigo', depthSmart: false, depthLift: true });
  });
});
