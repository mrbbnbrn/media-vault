// Real 3D (SHARP), an experiment: the picture drawn as a scene of 3D blobs
// (splat.ts, splatdraw.ts) in place of Depth3D, moved by the same camera and mouse.
// It lies over the plain picture; where the scene has a gap, the picture shows.
// A million blobs over the whole screen are a lot even for a good card: while the camera
// moves they are drawn with fewer pixels (splatdraw.ts MOVING_SCALE), stretched to the
// same place, and once more with all of them when it rests; then nothing is drawn.

import { useEffect, useRef, useState } from 'react';
import { atRest, cameraAt, easeToward, framePose, leaveRoute, mouseLean, mousePose, scalePose, takeRoute, sharedCamera, type CameraPath } from '../depth';
import { drawnRect, type Fit } from '../flip';
import { onLocked } from '../api';
import { MovingShown } from '../movingshown';
import { OneShared } from '../onesurface';
import { MOVING_SCALE, REST_MS, splatBox, splatDrawer, type SplatDrawer } from '../splatdraw';

interface Props {
  scene: Uint8Array;
  /** Its address: the picture's own path (depth.ts takeRoute). */
  picture: string;
  natural: { w: number; h: number };
  fit: Fit;
  halted: boolean;
  amount: number;
  mouse?: { react: number };
  motion: { shape: CameraPath; amount: number; speed: number };
  /** It is on screen (true), or can't be drawn here (false). */
  onLive: (ok: boolean) => void;
}

interface Surface {
  canvas: HTMLCanvasElement;
  d: SplatDrawer;
}

/**
 * One drawing surface for all pictures, as Depth3D's: a new one each time means a new WebGL context and its
 * programs. It holds the last scene, so it goes a minute after its last use and on lock.
 */
const shared = new OneShared<Surface>((t) => t.d.free());
void onLocked(() => shared.drop()).catch(() => {});

/** The shared surface when it is free, else one of its own (two pictures crossfading). Null: it can't be drawn here. */
function takeSurface(): { s: Surface; own: boolean } | null {
  const usable = (t: Surface) => !t.canvas.getContext('webgl2')?.isContextLost();
  const kept = shared.take(usable);
  if (kept) return { s: kept, own: false };
  const own = shared.taken;
  const canvas = document.createElement('canvas');
  canvas.className = 'depth3d';
  canvas.setAttribute('aria-hidden', 'true');
  const d = splatDrawer(canvas);
  if (!d) return null;
  const s = { canvas, d };
  if (!own) {
    shared.put(s);
    canvas.addEventListener('webglcontextlost', () => shared.lost(s));
  }
  return { s, own };
}

function giveBack({ s, own }: { s: Surface; own: boolean }) {
  s.d.clear();
  s.canvas.remove();
  if (own) s.d.free();
  else shared.giveBack(s);
}

export function Splat3D(props: Props) {
  const host = useRef<HTMLDivElement>(null);
  const [live, setLive] = useState(false);
  const now = useRef(props);
  now.current = props;
  const kick = useRef<() => void>(() => {});
  useEffect(() => {
    const el = host.current;
    if (!el) return;
    const taken = takeSurface();
    if (!taken) {
      now.current.onLive(false);
      return;
    }
    const { canvas, d } = taken.s;
    el.appendChild(canvas);
    d.load(props.scene);
    let raf = 0;
    /** It stands still: all its pixels are due (once). */
    let rest: ReturnType<typeof setTimeout> | null = null;
    let full = true;
    const goes = new MovingShown();
    let last = performance.now();
    const lean = { x: 0, y: 0 };
    const want = { x: 0, y: 0 };
    const picture = now.current.picture;
    const route = takeRoute(picture, performance.now());
    const frame = () => {
      raf = 0;
      const p = now.current;
      const cw = canvas.clientWidth || 1;
      const ch = canvas.clientHeight || 1;
      const t = performance.now();
      const dt = Math.min(t - last, 34);
      last = t;
      lean.x = easeToward(lean.x, want.x, dt);
      lean.y = easeToward(lean.y, want.y, dt);
      const pose = p.mouse ? mousePose(lean, p.amount) : scalePose(cameraAt(sharedCamera, p.motion.shape, p.motion.speed, t, !p.halted, route), p.amount * p.motion.amount);
      const box = drawnRect(cw, ch, p.natural.w, p.natural.h, p.fit);
      const f = framePose(pose, box.width, box.height, d.pivot);
      const still = p.mouse ? Math.abs(lean.x - want.x) + Math.abs(lean.y - want.y) <= 0.0005 : p.halted || atRest(sharedCamera, route);
      if (!still) full = false;
      // (Drawn in the same go as its size changes: the page never shows an empty canvas in between.)
      const b = splatBox(cw, ch, box, (window.devicePixelRatio || 1) * (full ? 1 : MOVING_SCALE));
      if (canvas.width !== b.W || canvas.height !== b.H) {
        canvas.width = b.W;
        canvas.height = b.H;
      }
      d.draw(f, b);
      goes.set(!still && !p.mouse);
      if (rest) clearTimeout(rest);
      rest = null;
      if (!still) raf = requestAnimationFrame(frame);
      else if (!full) {
        rest = setTimeout(() => {
          rest = null;
          full = true;
          kick.current();
        }, REST_MS);
      }
    };
    kick.current = () => {
      if (!raf) raf = requestAnimationFrame(frame);
    };
    const onMove = (e: PointerEvent) => {
      const m = now.current.mouse;
      if (!m) return;
      const b = canvas.getBoundingClientRect();
      const box = drawnRect(b.width, b.height, now.current.natural.w, now.current.natural.h, now.current.fit);
      const to = mouseLean((e.clientX - b.left - box.left - box.width / 2) / (box.width / 2 || 1), (e.clientY - b.top - box.top - box.height / 2) / (box.height / 2 || 1), m.react);
      want.x = to.x;
      want.y = to.y;
      kick.current();
    };
    const onLeave = () => {
      want.x = 0;
      want.y = 0;
      kick.current();
    };
    window.addEventListener('pointermove', onMove);
    document.documentElement.addEventListener('pointerleave', onLeave);
    const ro = new ResizeObserver(() => kick.current());
    ro.observe(el);
    const onLost = () => {
      cancelAnimationFrame(raf);
      goes.set(false);
      now.current.onLive(false);
    };
    canvas.addEventListener('webglcontextlost', onLost);
    frame();
    setLive(true);
    // The 3D under it goes once this has faded in over it (viewer-tools.css, 350 ms).
    const shown = setTimeout(() => now.current.onLive(true), 420);
    return () => {
      clearTimeout(shown);
      leaveRoute(picture, performance.now());
      cancelAnimationFrame(raf);
      if (rest) clearTimeout(rest);
      goes.set(false);
      kick.current = () => {};
      window.removeEventListener('pointermove', onMove);
      document.documentElement.removeEventListener('pointerleave', onLeave);
      canvas.removeEventListener('webglcontextlost', onLost);
      ro.disconnect();
      giveBack(taken);
    };
  }, [props.scene]);
  useEffect(() => kick.current(), [props.halted, props.fit, props.amount, props.mouse, props.motion.shape, props.motion.amount, props.motion.speed]);
  return <div ref={host} className={`depth3d-host${live ? ' live' : ''}`} aria-hidden="true" />;
}
