import { describe, expect, it } from 'vitest';
import { clampZoom, NO_ZOOM, realScale, zoomBy, zoomPercent, zoomTo, zoomToRect } from './viewerzoom';

const stage = { w: 1000, h: 500 };

describe('real size (the 1 key, and the % in the corner)', () => {
  it('a big photo: 100 % is far more than it fits at', () => {
    // 4000 px wide, fitting at 800 CSS px on a 125 % screen.
    const real = realScale(4000, 800, 1.25)!;
    expect(real).toBe(4);
    expect(zoomPercent(NO_ZOOM, real)).toBe(25);
    expect(zoomPercent(zoomTo(NO_ZOOM, real, 500, 250, stage), real)).toBe(100);
  });

  it('a small picture, enlarged to fit: 100 % is smaller, in the middle', () => {
    const real = realScale(200, 800, 1)!;
    const z = zoomTo(NO_ZOOM, real, 0, 0, stage, real);
    expect(z).toEqual({ s: 0.25, x: 375, y: 187.5 });
    expect(zoomPercent(z, real)).toBe(100);
    // Smaller than its own pixels: no. Bigger again: up to the fit and past it.
    expect(zoomBy(z, 0.5, 500, 250, stage, real).s).toBe(0.25);
    expect(zoomBy(z, 2, 500, 250, stage, real).s).toBe(0.5);
    expect(zoomBy(z, 4, 500, 250, stage, real)).toEqual(NO_ZOOM);
  });

  it('unknown size: the % of how it fits', () => {
    expect(realScale(0, 800, 1)).toBeNull();
    expect(zoomPercent({ s: 2, x: 0, y: 0 }, null)).toBe(200);
  });
});

describe('zooming', () => {
  it('keeps the point under the mouse where it is', () => {
    const z = zoomBy(NO_ZOOM, 2, 250, 100, stage, 4);
    // The picture point that was at (250, 100) is drawn there again.
    expect([z.x + 250 * z.s, z.y + 100 * z.s]).toEqual([250, 100]);
  });

  it('zooming out with the wheel stops where it fits', () => {
    expect(zoomBy({ s: 1.2, x: -10, y: 0 }, 0.5, 0, 0, stage, 0.25)).toEqual(NO_ZOOM);
    expect(zoomBy(NO_ZOOM, 0.5, 0, 0, stage, 0.25)).toEqual(NO_ZOOM);
  });

  it('dragging never loses the picture', () => {
    const z = clampZoom({ s: 2, x: 5000, y: -5000 }, stage);
    expect(z).toEqual({ s: 2, x: 500, y: -750 });
  });

  it('a drawn rectangle fills the stage', () => {
    const z = zoomToRect(NO_ZOOM, { x: 250, y: 125, w: 500, h: 250 }, stage);
    expect(z).toEqual({ s: 2, x: -500, y: -250 });
  });
});
