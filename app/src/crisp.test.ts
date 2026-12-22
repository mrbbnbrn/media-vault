import { describe, expect, it } from 'vitest';
import { behindHole, composeBehind, crispDepth, crispSize, cropInput, CROPS_MAX, fillCrops, grainOf, hidden, joinCrops, JUMP, planBehind, withoutNear } from './crisp';
import { autoStrength, edgeLoad, smartMove } from './smart3d';
import { motionPose, SHAPE_REACH, SHIFT } from './depth';
import type { DepthMap } from './api';

/** A picture w × h: red where `near`, blue elsewhere. */
function scene(w: number, h: number, near: (x: number, y: number) => boolean) {
  const px = new Uint8ClampedArray(w * h * 4);
  for (let y = 0; y < h; y++)
    for (let x = 0; x < w; x++) {
      const n = near((x + 0.5) / w, (y + 0.5) / h);
      px.set(n ? [200, 40, 40, 255] : [40, 60, 180, 255], (y * w + x) * 4);
    }
  return px;
}
function depthMap(w: number, h: number, f: (x: number, y: number) => number): DepthMap {
  const data = new Uint8Array(w * h);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) data[y * w + x] = Math.round(f((x + 0.5) / w, (y + 0.5) / h));
  return { w, h, data };
}

describe('crisp depth edges', () => {
  // The map's edge lies about one of its pixels beside the picture's own.
  const pic = scene(400, 300, (x) => x > 0.5);
  const low = depthMap(100, 100, (x) => (x > 0.508 ? 210 : 60));
  const big = crispDepth(low, pic, 400, 300);

  it("puts the jump on the picture's own edge, with nothing in between", () => {
    const row = big.data.subarray(150 * 400, 151 * 400);
    // (The map says 204; near things take a pixel of their rim along.)
    const at = row.indexOf(210);
    expect(at).toBeGreaterThanOrEqual(198);
    expect(at).toBeLessThanOrEqual(201);
    expect([...row].filter((v) => v !== 60 && v !== 210)).toHaveLength(0);
  });

  it('leaves slopes smooth', () => {
    const m = crispDepth(depthMap(100, 100, (x) => x * 255), scene(400, 300, () => false), 400, 300);
    for (let x = 1; x < 400; x++) expect(Math.abs(m.data[x] - m.data[x - 1])).toBeLessThanOrEqual(2);
  });

  it('carries the far side on under the near one only, as far as asked', () => {
    const b = planBehind(big, 30);
    const at = (x: number) => 150 * 400 + x;
    expect(b.zone[at(197)]).toBe(0);
    expect(b.zone[at(202)]).toBe(1);
    expect(b.zone[at(227)]).toBe(1);
    expect(b.zone[at(240)]).toBe(0);
    // The near thing itself is known much further in.
    expect(b.cover[at(300)]).toBe(1);
    expect(b.cover[at(190)]).toBe(0);
    expect(Math.abs(b.depth[at(215)] - 60)).toBeLessThanOrEqual(1);
    expect(b.depth[at(300)]).toBe(210);
  });

  it('makes a small picture\'s map as big as any', () => expect(crispSize(300, 200)).toEqual({ w: 1200, h: 800 }));

  it('goes on with what is right behind each thing: a ball before a post before a wall', () => {
    // Wall blue (40), post green (120) from 0.3 to 0.7, ball red (220) in its middle.
    const w = 300;
    const h = 300;
    const p = new Uint8ClampedArray(w * h * 4);
    const d = depthMap(w, h, (x, y) => (Math.hypot(x - 0.5, y - 0.5) < 0.12 ? 220 : x > 0.3 && x < 0.7 ? 120 : 40));
    for (let i = 0; i < w * h; i++) p.set(d.data[i] === 220 ? [200, 30, 30, 255] : d.data[i] === 120 ? [30, 180, 40, 255] : [30, 40, 200, 255], i * 4);
    const b = planBehind(d, 20);
    const seen = withoutNear(p, w, h, b, d);
    const at = (x: number, y: number) => [...seen.subarray((y * w + x) * 4, (y * w + x) * 4 + 3)];
    // Behind the ball the post, behind the post the wall; nothing red is left.
    const ball = at(120, 150);
    expect(ball[1]).toBeGreaterThan(150);
    expect(ball[0]).toBeLessThan(60);
    expect(at(97, 40)[2]).toBeGreaterThan(170);
    expect(Math.abs(b.depth[150 * w + 120] - 120)).toBeLessThanOrEqual(2);
    expect(Math.abs(b.depth[40 * w + 97] - 40)).toBeLessThanOrEqual(2);
    // A model that painted the wall there is not believed; one that painted a post is.
    const hole = behindHole(b, w, h);
    const wall = new Uint8ClampedArray(w * h * 4);
    const post = new Uint8ClampedArray(w * h * 4);
    for (let i = 0; i < w * h; i++) {
      wall.set([30, 40, 200, 255], i * 4);
      post.set([30, 190, 50, 255], i * 4);
    }
    const o = (150 * w + 120) * 4;
    expect(composeBehind(p, w, h, b, hole, seen, wall)[o + 1]).toBeGreaterThan(150);
    expect(composeBehind(p, w, h, b, hole, seen, post)[o + 2]).toBe(50);
  });

  it('never carries anything on along a slope', () => {
    const b = planBehind(depthMap(200, 200, (_x, y) => y * 255), 30);
    expect(b.zone.some((v) => v)).toBe(false);
    expect(JUMP).toBeGreaterThan(3);
  });

  it('fills behind with the background, not the near thing', () => {
    const b = planBehind(big, 30);
    const hole = behindHole(b, 400, 300);
    const out = composeBehind(pic, 400, 300, b, hole, withoutNear(pic, 400, 300, b, big), null);
    const o = (150 * 400 + 205) * 4;
    expect(out[o + 2]).toBeGreaterThan(130); // blue
    expect(out[o]).toBeLessThan(110);
    expect(Math.abs(out[o + 3] - 60)).toBeLessThanOrEqual(1);
    // Away from it: the picture.
    const p = (150 * 400 + 50) * 4;
    expect([...out.subarray(p, p + 3)]).toEqual([40, 60, 180]);
  });
});

describe('sharper fill', () => {
  const W = 1600;
  const H = 1000;
  const holeOf = (f: (x: number, y: number) => boolean) => {
    const a = new Float32Array(W * H);
    for (let y = 0; y < H; y++) for (let x = 0; x < W; x++) if (f(x, y)) a[y * W + x] = 1;
    return a;
  };
  const covered = (hole: Float32Array, cs: { x: number; y: number; w: number; h: number }[]) => {
    for (let y = 0; y < H; y += 3) for (let x = 0; x < W; x += 3) if (hole[y * W + x] && !cs.some((c) => x >= c.x && x < c.x + c.w && y >= c.y && y < c.y + c.h)) return false;
    return true;
  };

  it('looks closely at a small thing', () => {
    const hole = holeOf((x, y) => x > 700 && x < 900 && y > 300 && y < 600);
    const cs = fillCrops(hole, W, H);
    expect(cs).toHaveLength(1);
    expect(cs[0].w).toBe(512);
    expect(covered(hole, cs)).toBe(true);
  });

  it('keeps a big thing whole (cut up, a piece would see nothing but hole)', () => {
    const hole = holeOf((x, y) => x > 400 && x < 1100 && y > 100);
    const cs = fillCrops(hole, W, H);
    expect(cs).toHaveLength(1);
    expect(covered(hole, cs)).toBe(true);
  });

  it('cuts thin bands right across the picture into pieces, never too many, all of it covered', () => {
    const hole = holeOf((x, y) => Math.abs(y - 500 - 300 * Math.sin(x / 200)) < 18 || (x % 400 < 16 && y > 80));
    const cs = fillCrops(hole, W, H);
    expect(cs.length).toBeGreaterThan(3);
    expect(cs.length).toBeLessThanOrEqual(CROPS_MAX);
    expect(covered(hole, cs)).toBe(true);
    for (const c of cs) expect(c.x >= 0 && c.y >= 0 && c.x + c.w <= W && c.y + c.h <= H).toBe(true);
  });

  it('hides a rim around the hole from the model', () => {
    const a = new Float32Array(20 * 10);
    a[5 * 20 + 10] = 1;
    const b = hidden(a, 20, 10, 2);
    expect(b[5 * 20 + 12]).toBe(1);
    expect(b[7 * 20 + 8]).toBe(1);
    expect(b[5 * 20 + 13]).toBe(0);
    expect(b[2 * 20 + 10]).toBe(0);
    expect(b.reduce((s, v) => s + v, 0)).toBe(25);
  });

  it('nothing to fill: nothing to do', () => expect(fillCrops(new Float32Array(W * H), W, H)).toEqual([]));

  it('puts the pieces back where they were, and only in the hole', () => {
    const w = 700;
    const h = 600;
    const pic = scene(w, h, () => false);
    const hole = new Float32Array(w * h);
    for (let y = 200; y < 300; y++) for (let x = 300; x < 400; x++) hole[y * w + x] = 1;
    const [crop] = fillCrops(hole, w, h);
    const inp = cropInput(pic, w, hole, crop, 128);
    expect(inp.hole.some((v) => v === 255)).toBe(true);
    const green = new Uint8ClampedArray(128 * 128 * 4);
    for (let i = 0; i < 128 * 128; i++) green.set([0, 220, 0, 255], i * 4);
    const out = joinCrops(pic, w, h, hole, [{ crop, data: green, w: 128, h: 128 }]);
    expect(out[(250 * w + 350) * 4 + 1]).toBeGreaterThan(200);
    expect(out[(100 * w + 350) * 4 + 2]).toBe(180);
  });

  it('measures grain, not slopes', () => {
    const w = 300;
    const flat = new Uint8ClampedArray(w * w * 4);
    const noisy = new Uint8ClampedArray(w * w * 4);
    let s = 1;
    for (let i = 0; i < w * w; i++) {
      s = (s * 48271) % 2147483647;
      flat.fill((i % w) / 2, i * 4, i * 4 + 4);
      noisy.fill(100 + ((s % 21) - 10), i * 4, i * 4 + 4);
    }
    const none = new Float32Array(w * w);
    expect(grainOf(flat, w, w, none)).toBeLessThan(0.7);
    expect(grainOf(noisy, w, w, none)).toBeGreaterThan(2);
  });
});

describe('auto strength and smart camera', () => {
  const person = depthMap(200, 200, (x, y) => (Math.hypot((x - 0.5) / 0.2, (y - 0.6) / 0.45) < 1 ? 220 : 40));
  const land = depthMap(200, 200, (_x, y) => 20 + y * 220);
  const leaves = depthMap(256, 256, (x, y) => ((Math.floor(x * 16) + Math.floor(y * 16)) % 2 ? 230 : 30));

  it('gives calm pictures more movement than busy ones, always within bounds', () => {
    expect(edgeLoad(land)).toBeLessThan(0.1);
    expect(autoStrength(land, false)).toBeGreaterThan(1.4);
    expect(autoStrength(person, false)).toBeGreaterThan(0.8);
    expect(autoStrength(person, false)).toBeLessThan(1.3);
    expect(autoStrength(leaves, false)).toBe(0.5);
    expect(autoStrength(person, true)).toBeGreaterThan(autoStrength(person, false));
  });

  it('is about the same for a softened map', () => {
    const soft = depthMap(200, 200, (x, y) => 40 + 180 / (1 + Math.exp((Math.hypot((x - 0.5) / 0.2, (y - 0.6) / 0.45) - 1) * 40)));
    expect(Math.abs(autoStrength(soft, false) - autoStrength(person, false))).toBeLessThan(0.2);
  });

  it('picks an arc for a person, a push into a landscape, along a panorama', () => {
    expect(smartMove(person, 800, 1000).shape).toBe('arc');
    expect(smartMove(land, 1500, 1000).shape).toBe('push');
    expect(smartMove(land, 3000, 1000).shape).toBe('side');
    expect(smartMove(land, 400, 1000).shape).toBe('updown');
    expect(smartMove(leaves, 1000, 1000).shape).toBe('circle');
  });

  it('moves smoothly and stays within reach', () => {
    for (const s of ['arc', 'push', 'sway'] as const) {
      let last = motionPose(s, 0);
      for (let p = 0.002; p < 6; p += 0.002) {
        const q = motionPose(s, p);
        expect(Math.hypot(q.x, q.y)).toBeLessThanOrEqual(SHIFT * SHAPE_REACH);
        expect(Math.hypot(q.x - last.x, q.y - last.y)).toBeLessThan(SHIFT * 0.05);
        last = q;
      }
    }
  });
});
