// Zooming in the viewer: the sums on their own, so they can be tested. A zoom
// is a scale `s` on top of how the picture fits (1 = as it fits) and where the
// stage's top left corner moved to (x, y in screen pixels).

export interface Zoom {
  s: number;
  x: number;
  y: number;
}
export interface Size {
  w: number;
  h: number;
}

export const NO_ZOOM: Zoom = { s: 1, x: 0, y: 0 };
export const MAX_ZOOM = 64;

export const isZoomed = (z: Zoom) => Math.abs(z.s - 1) > 0.001;

/**
 * The scale at which one picture pixel is one screen pixel ("100 %"): the
 * picture's own width against the width it fits at (`fitted`, in CSS pixels;
 * `dpr` screen pixels each). Null while the size isn't known.
 */
export function realScale(naturalW: number, fittedW: number, dpr: number): number | null {
  if (!(naturalW > 0) || !(fittedW > 0) || !(dpr > 0)) return null;
  return naturalW / (fittedW * dpr);
}

/** What the badge says: how big the picture is drawn, in % of its own pixels (of how it fits, while its size isn't known). */
export function zoomPercent(z: Zoom, real: number | null): number {
  return Math.round((z.s / (real ?? 1)) * 100);
}

/**
 * Keeps at least part of the picture on screen. Smaller than it fits only goes
 * down to `min` (small pictures at their real size), in the middle.
 */
export function clampZoom(z: Zoom, stage: Size, min = 1): Zoom {
  const s = Math.min(MAX_ZOOM, Math.max(Math.min(1, min), z.s));
  if (Math.abs(s - 1) <= 0.001) return NO_ZOOM;
  const { w, h } = stage;
  if (s < 1) return { s, x: (w * (1 - s)) / 2, y: (h * (1 - s)) / 2 };
  return { s, x: Math.min(w * 0.5, Math.max(w * 0.5 - w * s, z.x)), y: Math.min(h * 0.5, Math.max(h * 0.5 - h * s, z.y)) };
}

/** To the scale `to`, with the point (px, py) of the stage staying where it is. */
export function zoomTo(z: Zoom, to: number, px: number, py: number, stage: Size, min = 1): Zoom {
  const s = Math.min(MAX_ZOOM, Math.max(Math.min(1, min), to));
  const k = s / z.s;
  return clampZoom({ s, x: px - (px - z.x) * k, y: py - (py - z.y) * k }, stage, min);
}

/**
 * Bigger or smaller by `factor` around a point. Zooming out stops where the
 * picture fits; from a smaller one (a small picture at its real size), at `real`.
 */
export function zoomBy(z: Zoom, factor: number, px: number, py: number, stage: Size, real: number | null): Zoom {
  return zoomTo(z, z.s * factor, px, py, stage, z.s < 0.999 ? Math.min(z.s, real ?? 1) : 1);
}

/** The drawn rectangle fills the stage. */
export function zoomToRect(z: Zoom, r: { x: number; y: number; w: number; h: number }, stage: Size): Zoom {
  const s = Math.min(MAX_ZOOM, z.s * Math.min(stage.w / r.w, stage.h / r.h));
  const cx = (r.x + r.w / 2 - z.x) / z.s;
  const cy = (r.y + r.h / 2 - z.y) / z.s;
  return clampZoom({ s, x: stage.w / 2 - s * cx, y: stage.h / 2 - s * cy }, stage);
}
