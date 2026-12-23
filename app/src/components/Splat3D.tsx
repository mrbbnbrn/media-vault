// Real 3D (SHARP), an experiment: the picture drawn as a scene of 3D blobs
// (splat.ts, splatdraw.ts) in place of Depth3D, moved by the same camera and mouse.
// It lies over the plain picture; where the scene has a gap, the picture shows.

import { useEffect, useRef, useState } from 'react';
import { atRest, cameraAt, easeToward, framePose, leaveRoute, mouseLean, mousePose, scalePose, takeRoute, sharedCamera, type CameraPath } from '../depth';
import { drawnRect, type Fit } from '../flip';
import { splatDrawer } from '../splatdraw';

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

export function Splat3D(props: Props) {
  const host = useRef<HTMLDivElement>(null);
  const [live, setLive] = useState(false);
  const now = useRef(props);
  now.current = props;
  const kick = useRef<() => void>(() => {});
  useEffect(() => {
    const el = host.current;
    if (!el) return;
    const canvas = document.createElement('canvas');
    canvas.className = 'depth3d';
    canvas.setAttribute('aria-hidden', 'true');
    el.appendChild(canvas);
    const d = splatDrawer(canvas);
    if (!d) {
      canvas.remove();
      now.current.onLive(false);
      return;
    }
    d.load(props.scene);
    let raf = 0;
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
      const r = window.devicePixelRatio || 1;
      const bw = Math.max(1, Math.round(cw * r));
      const bh = Math.max(1, Math.round(ch * r));
      if (canvas.width !== bw || canvas.height !== bh) {
        canvas.width = bw;
        canvas.height = bh;
      }
      const t = performance.now();
      const dt = Math.min(t - last, 34);
      last = t;
      lean.x = easeToward(lean.x, want.x, dt);
      lean.y = easeToward(lean.y, want.y, dt);
      const pose = p.mouse ? mousePose(lean, p.amount) : scalePose(cameraAt(sharedCamera, p.motion.shape, p.motion.speed, t, !p.halted, route), p.amount * p.motion.amount);
      const box = drawnRect(cw, ch, p.natural.w, p.natural.h, p.fit);
      const f = framePose(pose, box.width, box.height, d.pivot);
      const w = Math.round(box.width * r);
      const h = Math.round(box.height * r);
      d.draw(f, { x: Math.round(box.left * r), y: bh - Math.round(box.top * r) - h, w, h });
      const still = p.mouse ? Math.abs(lean.x - want.x) + Math.abs(lean.y - want.y) <= 0.0005 : p.halted || atRest(sharedCamera, route);
      if (!still) raf = requestAnimationFrame(frame);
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
    const onLost = () => now.current.onLive(false);
    canvas.addEventListener('webglcontextlost', onLost);
    frame();
    setLive(true);
    // The 3D under it goes once this has faded in over it (viewer-tools.css, 350 ms).
    const shown = setTimeout(() => now.current.onLive(true), 420);
    return () => {
      clearTimeout(shown);
      leaveRoute(picture, performance.now());
      cancelAnimationFrame(raf);
      kick.current = () => {};
      window.removeEventListener('pointermove', onMove);
      document.documentElement.removeEventListener('pointerleave', onLeave);
      canvas.removeEventListener('webglcontextlost', onLost);
      ro.disconnect();
      d.free();
      canvas.remove();
    };
  }, [props.scene]);
  useEffect(() => kick.current(), [props.halted, props.fit, props.amount, props.mouse, props.motion.shape, props.motion.amount, props.motion.speed]);
  return <div ref={host} className={`depth3d-host${live ? ' live' : ''}`} aria-hidden="true" />;
}
