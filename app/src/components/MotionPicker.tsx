// The camera motions as small moving scenes: the chooser of the 3D menu (Panel3D.tsx) and of the 3D
// settings window (DepthSettings.tsx). They move the way the real pictures do (depth.ts motionPose).

import { useEffect, useRef, type RefObject } from 'react';
import { DOLLY, motionPose, SHIFT, type CameraPath } from '../depth';
import { MOTION_GROUPS, type CameraChoice } from '../motions';

/** How deep the four layers of the little scene are (sky, hills, ground, someone in front). */
const DEEP = [0, 0.25, 0.6, 1];
/** Once round, in the chooser (ms). */
const ROUND = 5200;
const SHUFFLE: CameraPath[] = ['pushin', 'slide', 'crane', 'swoop'];

function pathAt(id: CameraChoice, t: number): { path: CameraPath; phase: number } {
  const phase = t / ROUND;
  if (id === 'smart') return { path: 'arc', phase };
  if (id === 'shuffle') return { path: SHUFFLE[Math.floor(phase) % SHUFFLE.length], phase: phase % 1 };
  // (Settle rests at the end: here it comes again after a moment.)
  return { path: id, phase: id === 'settle' ? phase % 1.5 : phase };
}

function draw(svg: Element, t: number) {
  const { path, phase } = pathAt(svg.getAttribute('data-mini') as CameraChoice, t);
  const p = motionPose(path, phase);
  const still = p.hold ? 1 : 0.5;
  const [x, y, z, near] = [p.x / SHIFT, p.y / SHIFT, p.dolly / DOLLY, (p.close ?? 0) / 0.15];
  const turn = (((p.roll ?? 0) * 180) / Math.PI) * 3;
  for (let i = 0; i < svg.children.length && i < DEEP.length; i++) {
    const d = DEEP[i];
    const k = (d - still) * 8;
    const s = 1 + z * (0.05 + d * 0.28) + near * (1 - d) * 0.6;
    svg.children[i].setAttribute('transform', `translate(32 20) rotate(${turn.toFixed(2)}) translate(${(x * k).toFixed(2)} ${(y * k).toFixed(2)}) scale(${s.toFixed(3)}) translate(-32 -20)`);
  }
}

/** Moves every little scene inside `box` (one clock for all; standing still when Windows asks for less movement). */
export function useMotionMinis(box: RefObject<HTMLElement | null>) {
  useEffect(() => {
    if (typeof requestAnimationFrame === 'undefined') return;
    const all = () => box.current?.querySelectorAll('[data-mini]') ?? [];
    if (typeof matchMedia !== 'undefined' && matchMedia('(prefers-reduced-motion: reduce)').matches) {
      for (const s of all()) draw(s, ROUND * 0.2);
      return;
    }
    let raf = 0;
    let last = 0;
    const step = (t: number) => {
      raf = requestAnimationFrame(step);
      if (t - last < 30) return; // small pictures: 30 a second is plenty
      last = t;
      for (const s of all()) draw(s, t);
    };
    raf = requestAnimationFrame(step);
    return () => cancelAnimationFrame(raf);
  }, [box]);
}

export function MotionMini({ id }: { id: CameraChoice }) {
  return (
    <svg className="motion-mini" data-mini={id} viewBox="0 0 64 40" preserveAspectRatio="xMidYMid slice" aria-hidden="true">
      <g><rect x="-30" y="-30" width="124" height="100" fill="#4b6580" /><circle cx="48" cy="12" r="5" fill="#ffe2b0" /></g>
      <g><path d="M-30 40 4 12 18 26 36 8 60 30 94 14V70H-30z" fill="#7d8ca6" /></g>
      <g><path d="M-30 32Q20 27 94 33V70H-30z" fill="#33474d" /></g>
      <g><path d="M20 70V34a11 11 0 0 1 22 0v36z" fill="#c9613a" /><circle cx="31" cy="19" r="6.5" fill="#e6b08c" /></g>
    </svg>
  );
}

/** All motions in their groups. `onTry`: pointed at (null: not any more). `skip`: not offered here. */
export function MotionPicker(props: { value: CameraChoice; onPick: (id: CameraChoice) => void; onTry?: (id: CameraChoice | null) => void; skip?: CameraChoice[] }) {
  const box = useRef<HTMLDivElement>(null);
  useMotionMinis(box);
  return (
    <div className="motion-pick" ref={box} role="radiogroup" aria-label="Camera motion">
      {MOTION_GROUPS.map((g) => (
        <div key={g.name}>
          <h4>{g.name}</h4>
          <div className="motion-grid">
            {g.motions.filter((m) => !props.skip?.includes(m.id)).map((m) => (
              <button key={m.id} type="button" role="radio" aria-checked={props.value === m.id} className={props.value === m.id ? 'on' : ''} title={m.text} data-motion={m.id}
                onClick={() => props.onPick(m.id)}
                onPointerEnter={() => props.onTry?.(m.id)} onPointerLeave={() => props.onTry?.(null)}
                onFocus={(e) => { if (e.currentTarget.matches?.(':focus-visible')) props.onTry?.(m.id); }} onBlur={() => props.onTry?.(null)}>
                <MotionMini id={m.id} />
                <span>{m.name}</span>
              </button>
            ))}
          </div>
        </div>
      ))}
    </div>
  );
}
