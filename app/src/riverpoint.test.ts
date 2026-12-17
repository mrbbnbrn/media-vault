import { describe, expect, it } from 'vitest';
import { Deck, fill, hitTest, seeded, step, type Drifter, type Spawner, type View } from './river';
import { LOOK_MS, ofKind, pointedAt, RESTED_MS, riverKinds } from './riverplay';

describe('what the mouse in the river points at', () => {
  it('a card it moved onto is held for a good look, a card that drifts under it is not', () => {
    expect(pointedAt(null, 7, 0)).toBeNull();
    expect(pointedAt(5, null, 0)).toBe(5);
    expect(pointedAt(5, 5, LOOK_MS - 1)).toBe(5);
    expect(pointedAt(5, 5, LOOK_MS)).toBeNull();
    // After it was let go the mouse still lies on it: not picked up again until it moves.
    expect(pointedAt(5, null, LOOK_MS + 20)).toBeNull();
    expect(pointedAt(6, 5, RESTED_MS)).toBeNull();
    expect(pointedAt(6, 5, RESTED_MS - 1)).toBe(6);
  });

  it('a mouse left lying in the middle holds one card for a moment, then nothing for the next ten minutes', () => {
    const v: View = { w: 2560, h: 1440, reduced: false };
    const deck = new Deck(400, seeded(4));
    let list: Drifter[] = [];
    const s: Spawner = { rand: seeded(3), pick: () => ({ item: deck.next(new Set(list.map((d) => d.item))), aspect: 4 / 3 }) };
    list = fill(v, s);
    let hovered: number | null = null;
    let held = 0;
    let crossed = 0;
    const dt = 1 / 20;
    for (let i = 0; i < 600 / dt; i++) {
      const t = i * dt;
      const under = hitTest(list, v.w / 2, v.h / 2, t, v, hovered)?.key ?? null;
      hovered = pointedAt(under, hovered, t * 1000);
      if (under != null) crossed++;
      if (hovered != null && t * 1000 > LOOK_MS) held++;
      step(list, dt, 1, v, s, hovered);
    }
    expect(held).toBe(0);
    // (Cards really did drift under it.)
    expect(crossed * dt).toBeGreaterThan(60);
  });
});

describe('what drifts by', () => {
  it('pictures (GIFs too), videos or both; anything else reads as both', () => {
    expect(['image', 'gif', 'video'].map((k) => ofKind(k as 'image', 'pictures'))).toEqual([true, true, false]);
    expect(['image', 'gif', 'video'].map((k) => ofKind(k as 'image', 'videos'))).toEqual([false, false, true]);
    expect(['image', 'gif', 'video'].every((k) => ofKind(k as 'image', 'both'))).toBe(true);
    expect([riverKinds('videos'), riverKinds(undefined), riverKinds('music')]).toEqual(['videos', 'both', 'both']);
  });
});

