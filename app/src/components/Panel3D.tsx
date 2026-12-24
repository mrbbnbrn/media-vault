// The viewer's 3D menu: a panel beside the picture, which stays bright and moves on while anything is
// changed. On top the looks (looks3d.ts: one click sets everything), under them how it moves, the
// effects, and the edges, on three tabs. Every change shows at once, can be undone here, and "Before"
// (held down) shows the picture as it was when the panel was opened.
// Videos and GIFs have the movement, and their own Prepare 3D (video3d.ts).
// The words are threedwords.ts' where a choice is also in Settings.

import { useCallback, useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from 'react';
import type { ViewerSettings } from '../api';
import { autoSoft, depthPack, depthSetup, edgesSetting, NO_DEPTH_PACK } from '../depth';
import { inpaintChoice } from '../inpaint';
import { edgesStrength } from '../layers';
import {
  behindOf, BEHIND, cameraOf, cameraSet, edgesOf, EDGES, forMoving, inTurn, LOOK_NAME, lookNow, lookReset, LOOKS_3D, lookSet, MOST_LOOKS, moveOf, MOVES, myLook, any3d, on3d, set3d,
  type Behind3d, type Edges3d, type LookId, type Move3d, type Set3d,
} from '../looks3d';
import { motionWords, type CameraChoice } from '../motions';
import { packText } from '../packs';
import { viewerPrefs } from '../prefs';
import { openSettings } from '../settingslink';
import { WORDS_3D as W } from '../threedwords';
import { DepthModelChoice } from './DepthModels';
import { useOnRelease } from './DepthSettings';
import { CloseIcon } from './Icons';
import { InpaintModelChoice } from './InpaintModels';
import { MotionMini, MotionPicker, useMotionMinis } from './MotionPicker';
import { SubjectModelChoice } from './SubjectModels';

type Tab = 'move' | 'effects' | 'edges' | 'video';
type Effect = 'lift' | 'focus' | 'only' | 'border' | 'beat';
const EFFECTS: { id: Effect; key: 'depthLift' | 'depthFocus' | 'depthSubjectOnly' | 'depthBorder' | 'depthBeat'; name: string; hint: string; text: string }[] = [
  { id: 'lift', key: 'depthLift', name: W.lift.name, hint: 'the subject comes forward', text: W.lift.text },
  { id: 'focus', key: 'depthFocus', name: W.focus.name, hint: 'blurs near and far, like a lens', text: W.focus.text },
  { id: 'only', key: 'depthSubjectOnly', name: 'Subject only', hint: 'the background stays still', text: W.subjectOnly.text },
  { id: 'border', key: 'depthBorder', name: W.border.name, hint: 'paints past the edges', text: W.border.text },
  { id: 'beat', key: 'depthBeat', name: 'Beat', hint: 'pulses with music', text: W.beat.text },
];
const MOVE_SAYS: Record<Move3d, string> = {
  still: 'The camera stands still. Lift-off and Focus still show.',
  self: 'Moves by itself, in slideshows and while a picture is just open.',
  mouse: 'Follows your mouse.',
  wiggle: 'Jumps between a few viewpoints, the look of old 3D film cameras.',
};
const EDGE_SAYS: Record<Edges3d, string> = {
  soft: 'Smooth; edges can stretch a little.',
  outline: "The depth follows the subject's outline.",
  crisp: "Clean cuts exactly on the picture's edges, and what is behind them is filled in.",
};
const BEHIND_SAYS: Record<Behind3d, string> = {
  stretch: 'The background is stretched a little where the subject moves away. The quickest.',
  fill: 'The background is painted in behind the subject, so it shows there when the camera moves.',
  fine: "Painted from close-ups, with the photo's grain. A little slower, once per picture.",
};
const percent = (v: number) => `${Math.round(v * 100)}%`;

// The tab it was last on (until the app closes).
let lastTab: Tab = 'move';

function Seg<T extends string | number>(props: { label: string; value: T; options: [T, string, string?][]; onChange: (v: T) => void; quiet?: boolean; say: string }) {
  return (
    <>
      <div role="radiogroup" aria-label={props.label} className={`seg3${props.quiet ? ' quiet' : ''}`}>
        {props.options.map(([v, text, no]) => (
          <button key={String(v)} type="button" role="radio" aria-checked={props.value === v} className={props.value === v ? 'on' : ''} disabled={!!no} title={no}
            onClick={() => props.onChange(v)}>{text}</button>
        ))}
      </div>
      <p className="say">{props.say}</p>
    </>
  );
}

interface SliderProps { id: string; name: string; hint: string; min: number; max: number; step: number; value: number; onChange: (v: number) => void; fmt?: (v: number) => string }
const sliderHead = (p: SliderProps, v: number) => (
  <>
    <label htmlFor={p.id}>{p.name}<small>{p.hint}</small></label>
    <output htmlFor={p.id}>{(p.fmt ?? percent)(v)}</output>
  </>
);
function Slider(p: SliderProps) {
  return (
    <div className="slide3">
      {sliderHead(p, p.value)}
      <input id={p.id} type="range" min={p.min} max={p.max} step={p.step} value={p.value} onChange={(e) => p.onChange(Number(e.target.value))} />
    </div>
  );
}
/** The same, used when you let go (these make something new for each picture). */
function ReleaseSlider(p: SliderProps) {
  const input = useOnRelease(p.value, p.onChange);
  return (
    <div className="slide3">
      {sliderHead(p, input.value)}
      <input id={p.id} type="range" min={p.min} max={p.max} step={p.step} {...input} />
    </div>
  );
}

function Switch(props: { on: boolean; name: string; hint: string; title?: string; onChange: (on: boolean) => void; children?: ReactNode }) {
  return (
    <div className="row3">
      <button type="button" role="switch" aria-checked={props.on} title={props.title} onClick={() => props.onChange(!props.on)}>
        <span className="sw3" />
        <span className="w3"><span>{props.name}</span><small>{props.hint}</small></span>
      </button>
      {props.children}
    </div>
  );
}

/** The camera motion in use, moving; a click opens the chooser. */
function CameraButton({ id, onClick }: { id: CameraChoice; onClick: () => void }) {
  const box = useRef<HTMLButtonElement>(null);
  useMotionMinis(box);
  return (
    <button ref={box} type="button" className="cam3" onClick={onClick}>
      <MotionMini id={id} />
      <span><b>{motionWords(id).name}</b><small>{motionWords(id).text}</small></span>
      <em>Change ›</em>
    </button>
  );
}

/** Rarely needed settings, one click away. */
function More({ children }: { children: ReactNode }) {
  const [open, setOpen] = useState(false);
  return open ? <>{children}</> : <button type="button" className="link more3" aria-expanded={false} onClick={() => setOpen(true)}>More…</button>;
}

/** Small drawings for the looks. */
const LOOK_ART: Record<LookId | 'mine' | 'save', ReactNode> = {
  calm: <path className="l" d="M14 20q9-9 18 0t18 0" />,
  clean: <path className="p" d="M20 38V22a12 12 0 0 1 24 0v16z" />,
  portrait: <><circle className="b" cx="15" cy="14" r="5" /><circle className="b" cx="51" cy="20" r="7" /><path className="p" d="M20 38V24a12 12 0 0 1 24 0v14z" /></>,
  popout: <><rect className="f" x="12" y="11" width="40" height="21" /><path className="p" d="M22 38V18a10 10 0 0 1 20 0v20z" /></>,
  wiggle: <><path className="p" opacity="0.45" d="M14 38V24a9 9 0 0 1 18 0v14z" /><path className="p" d="M31 38V24a9 9 0 0 1 18 0v14z" /></>,
  real: <path className="l" d="m32 5 15 7.500v13L32 33l-15-7.500v-13zM17 12.500l15 7.500 15-7.500M32 20v13" />,
  mine: <path className="l" d="m32 8 3.800 8.300 9 1-6.700 6 1.900 8.900-8-4.500-8 4.500 1.900-8.900-6.700-6 9-1z" />,
  save: <path className="l" d="M32 11v16M24 19h16" />,
};
const LookArt = ({ of }: { of: keyof typeof LOOK_ART }) => <svg viewBox="0 0 64 38" preserveAspectRatio="xMidYMid slice" aria-hidden="true">{LOOK_ART[of]}</svg>;

/** Everything "Undo" and "Before" put back. */
const snap = (p: ViewerSettings): Set3d => ({
  ...set3d(p), depthOff: p.depthOff, depthLook: p.depthLook, depthLooks: p.depthLooks, depthMoving: p.depthMoving, depthMovingAmount: p.depthMovingAmount,
  depthWiggleGifWidth: p.depthWiggleGifWidth,
});
const alike = (a: Set3d, b: Set3d) => JSON.stringify(a) === JSON.stringify(b);

export interface Panel3DProps {
  /** The settings as they are saved (not what "switched off" or a motion pointed at makes of them). */
  prefs: ViewerSettings;
  /** A video or an animated GIF is open (null: a still picture). */
  moving: { thing: 'video' | 'GIF'; prepare: { label: string; hint?: string; disabled?: boolean; onSelect: () => void } | null; has: string | null } | null;
  /** Change the 3D settings; what can't be used (a model that is not installed) is left out and said. False: nothing was changed. */
  apply: (patch: Set3d) => Promise<boolean>;
  /** Put settings back as they were, whatever they need. */
  restore: (patch: Set3d) => void;
  onTry: (c: CameraChoice | null) => void;
  onClose: () => void;
  say: (text: string) => void;
  /** A look's name is being typed (a slideshow waits meanwhile). */
  onNaming: (on: boolean) => void;
  bpm?: number | null;
  saveSubject?: { busy: boolean; run: () => void };
  saveWiggle?: { busy: boolean; ready: boolean; mb: string; run: () => void };
}

export function Panel3D(props: Panel3DProps) {
  const { prefs: p, moving, onTry } = props;
  const box = useRef<HTMLElement>(null);
  const [tab, setTabRaw] = useState<Tab>(lastTab);
  const [page, setPage] = useState<'' | 'motions' | 'models'>('');
  const [open, setOpen] = useState<Effect | null>(null);
  const [tried, setTried] = useState<CameraChoice | null>(null);
  const [overLook, setOverLook] = useState<string | null>(null);
  const [naming, setNaming] = useState<string | null>(null);
  const [noDepth, setNoDepth] = useState<string | null>(null);
  const setTab = (t: Tab) => {
    lastTab = t;
    setTabRaw(t);
  };
  // (A picture has no "This video" tab, a video no Effects and Edges.)
  const shownTab: Tab = moving ? (tab === 'move' ? 'move' : 'video') : tab === 'video' ? 'effects' : tab;
  const fill = !!inpaintChoice(p);

  useEffect(() => {
    let alive = true;
    void depthPack(true).then((i) => alive && setNoDepth(i && !i.available ? packText(i.problem, NO_DEPTH_PACK) : null));
    return () => {
      alive = false;
    };
  }, [p.depthModel]);

  // It stands on the row of buttons, however tall that is (videos have the play bar too).
  const [foot, setFoot] = useState(80);
  useLayoutEffect(() => {
    const bar = box.current?.closest('.player')?.querySelector<HTMLElement>('.p-controls');
    if (!bar || typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(() => setFoot(Math.max(60, bar.offsetHeight - 32)));
    ro.observe(bar);
    return () => ro.disconnect();
  }, []);

  // ---- changing, undoing, comparing ----
  const past = useRef<Set3d[]>([]);
  const [steps, setSteps] = useState(0);
  const lastTag = useRef({ tag: '', at: 0 });
  /** `tag`: a slider being moved is one step to undo, not a hundred. */
  const change = useCallback((patch: Set3d, tag = '') => inTurn(async () => {
    const was = snap(viewerPrefs());
    const now = performance.now();
    const same = !!tag && lastTag.current.tag === tag && now - lastTag.current.at < 1500;
    lastTag.current = { tag, at: now };
    if (!same) {
      past.current = [...past.current.slice(-49), was];
      setSteps(past.current.length);
    }
    const done = await props.apply(patch);
    if (!done && !same) {
      past.current = past.current.filter((x) => x !== was);
      setSteps(past.current.length);
    }
    return done;
  }), [props.apply]);
  const undo = () => inTurn(async () => {
    lastTag.current = { tag: '', at: 0 };
    // (A step that changed nothing you can see is passed over.)
    const now = snap(viewerPrefs());
    let back = past.current.pop();
    while (back && alike(back, now)) back = past.current.pop();
    setSteps(past.current.length);
    if (back) props.restore(back);
  });
  const [opened] = useState(() => snap(viewerPrefs()));
  const held = useRef<Set3d | null>(null);
  const down = useRef(false);
  const [holding, setHolding] = useState(false);
  const restore = useRef(props.restore);
  restore.current = props.restore;
  const hold = () => {
    if (down.current) return;
    down.current = true;
    void inTurn(async () => {
      if (!down.current || held.current) return; // (let go again before a change under way was done)
      const now = snap(viewerPrefs());
      if (alike(now, opened)) return props.say('Nothing was changed since you opened the 3D menu');
      held.current = now;
      setHolding(true);
      restore.current(opened);
    });
  };
  const letGo = useRef(() => {
    if (!down.current) return;
    down.current = false;
    void inTurn(async () => {
      const back = held.current;
      if (!back) return;
      held.current = null;
      setHolding(false);
      restore.current(back);
    });
  }).current;
  useEffect(() => {
    // However it ends (the window left, the vault locked, the panel closed), the settings go back to what you made.
    for (const e of ['pointerup', 'pointercancel', 'blur'] as const) window.addEventListener(e, letGo);
    return () => {
      for (const e of ['pointerup', 'pointercancel', 'blur'] as const) window.removeEventListener(e, letGo);
      letGo();
    };
  }, [letGo]);

  // ---- a motion pointed at shows on the picture ----
  const leaving = useRef<ReturnType<typeof setTimeout>>(undefined);
  const tryIt = (c: CameraChoice | null, now = true) => {
    clearTimeout(leaving.current);
    if (!now) return void (leaving.current = setTimeout(() => tryIt(null), 150));
    setTried(c);
    onTry(c);
  };
  useEffect(() => () => {
    clearTimeout(leaving.current);
    onTry(null);
  }, [onTry]);
  const go = (to: '' | 'motions' | 'models') => {
    tryIt(null);
    setPage(to);
    if (box.current) box.current.querySelector('.body3')?.scrollTo?.(0, 0);
  };

  const on = on3d(p, !!moving);
  const switch3d = () => {
    if (on) return void change(moving ? { depthMoving: false } : { depthOff: true });
    const move: Set3d = moving ? (p.depthAuto || p.depthMouse ? {} : forMoving(MOVES.self)) : any3d(p) ? {} : MOVES.self;
    void change({ ...move, depthOff: false, ...(moving ? { depthMoving: true } : {}) });
  };

  const { onNaming } = props;
  const isNaming = naming != null;
  useEffect(() => {
    if (!isNaming) return;
    onNaming(true);
    return () => onNaming(false);
  }, [isNaming, onNaming]);

  // ---- looks ----
  const now = lookNow(p, fill);
  const looks = p.depthLooks ?? [];
  const pickLook = async (id: string) => {
    const set = lookSet(p, id, fill);
    if (!set) return;
    // The very first look picked: what you had set by hand is kept as a look of your own.
    const own = 'My settings';
    const keep = !now && any3d(p) && looks.length < MOST_LOOKS && !looks.some((l) => l.name === own);
    const done = await change({ ...set, depthOff: false, depthLook: id, ...(keep ? { depthLooks: [...looks, { name: own, set: set3d(p) }] } : {}) });
    if (done && keep) props.say(`What you had is kept as the look “${own}”`);
  };
  const saveLook = () => {
    const name = (naming ?? '').trim().slice(0, LOOK_NAME);
    if (!name) return;
    const at = looks.findIndex((l) => l.name === name);
    const it = { name, set: set3d(p) };
    void change({ depthLooks: at >= 0 ? looks.map((l, i) => (i === at ? it : l)) : [...looks, it], depthLook: myLook(name) });
    setNaming(null);
    props.say(at >= 0 ? `The look “${name}” is now as the picture is` : `Saved as the look “${name}”`);
  };
  const dropLook = (name: string) => {
    void change({ depthLooks: looks.filter((l) => l.name !== name) });
    props.say(`The look “${name}” is deleted · Undo brings it back`);
  };
  const freeName = () => {
    for (let i = 1; ; i++) {
      const n = i === 1 ? 'My look' : `My look ${i}`;
      if (!looks.some((l) => l.name === n)) return n;
    }
  };
  const lookText = (id: string | null) => LOOKS_3D.find((l) => l.id === id)?.text ?? (id ? 'Your own look, with all its amounts.' : 'One click sets everything below.');

  const looksPart = (
    <section>
      <h3>Look {now?.changed && <small>{now.name}, changed by you</small>}</h3>
      <div className="looks3">
        {LOOKS_3D.map((l) => (
          <button key={l.id} type="button" className={`look3${now?.id === l.id ? ' on' : ''}`} aria-pressed={now?.id === l.id} title={l.text} data-look={l.id}
            onPointerEnter={() => setOverLook(l.id)} onPointerLeave={() => setOverLook(null)} onClick={() => void pickLook(l.id)}>
            <LookArt of={l.id} /><span>{l.name}</span>
          </button>
        ))}
        {looks.map((l) => (
          <div key={l.name} className="own3">
            <button type="button" className={`look3${now?.id === myLook(l.name) ? ' on' : ''}`} aria-pressed={now?.id === myLook(l.name)} title={`Your own look “${l.name}”`}
              onPointerEnter={() => setOverLook(myLook(l.name))} onPointerLeave={() => setOverLook(null)} onClick={() => void pickLook(myLook(l.name))}>
              <LookArt of="mine" /><span className="ellipsis">{l.name}</span>
            </button>
            <button type="button" className="drop3" aria-label={`Delete the look “${l.name}”`} title="Delete this look" onClick={() => dropLook(l.name)}><CloseIcon size={9} /></button>
          </div>
        ))}
        {looks.length < MOST_LOOKS && (
          <button type="button" className="look3" title="Save what is set now as a look of your own" onClick={() => setNaming(now?.id.startsWith('my:') ? now.name : freeName())}>
            <LookArt of="save" /><span>Save mine</span>
          </button>
        )}
      </div>
      {naming != null ? (
        <form className="name3" onSubmit={(e) => { e.preventDefault(); saveLook(); }}>
          <input type="text" autoComplete="off" spellCheck={false} value={naming} maxLength={LOOK_NAME} aria-label="Name of the look" autoFocus onFocus={(e) => e.currentTarget.select()} onChange={(e) => setNaming(e.target.value)}
            onKeyDown={(e) => { if (e.key === 'Escape') { e.stopPropagation(); setNaming(null); } }} />
          <button type="submit" className="btn btn-sm btn-primary" disabled={!naming.trim()}>{looks.some((l) => l.name === naming.trim()) ? 'Replace' : 'Save'}</button>
          <button type="button" className="btn btn-sm" onClick={() => setNaming(null)}>Cancel</button>
        </form>
      ) : <p className="say">{lookText(overLook ?? now?.id ?? null)}</p>}
    </section>
  );

  // ---- movement ----
  const move = moveOf(p, !!moving);
  const cam = cameraOf(p, !!moving);
  /** On a video or GIF: 3D is on there then, and the pictures' Wiggle and Smart camera stay as they are. */
  const here = (s: Set3d): Set3d => ({ ...(moving ? forMoving(s) : s), depthOff: false });
  const setMove = (m: Move3d) => void change(here(MOVES[m]));
  const amount = (key: 'depthAmount' | 'depthMotion' | 'depthSpeed' | 'depthReact' | 'depthMovingAmount' | 'depthLiftAmount' | 'depthFocusBlur' | 'depthFocusRange' | 'depthFocusPullSec'
    | 'depthBeatAmount' | 'depthWiggleSpeed' | 'depthBorderSize' | 'depthEdgesStrength' | 'depthEdges') => (v: number) => void change({ [key]: v }, key);
  const autoSwitch = <Switch on={!!p.depthAutoAmount} name={W.auto.name} hint="busy pictures move less" title={W.auto.text} onChange={(v) => void change({ depthAutoAmount: v })} />;
  /** The camera stands still: these only show when it moves. */
  const unseen = !moving && move === 'still' && [p.depthSubjectOnly && 'Subject only', p.depthBorder && W.border.name, p.depthBeat && 'Beat', p.depthCrisp && 'Crisp edges', p.depthEdges3d && 'Outline edges',
    p.depthLayered && 'Fill in'].filter(Boolean).join(', ');
  const movePart = (
    <section>
      <Seg label="How it moves" value={move} onChange={setMove} say={MOVE_SAYS[move]}
        options={moving ? [['self', 'By itself'], ['mouse', 'With mouse']] : [['still', 'Still'], ['self', 'By itself'], ['mouse', 'With mouse'], ['wiggle', 'Wiggle']]} />
      {move === 'self' && (
        <CameraButton id={cam} onClick={() => go('motions')} />
      )}
      {move === 'wiggle' ? (
        <>
          <Seg label="Views" quiet value={Math.min(4, Math.max(2, p.depthWiggleViews ?? 3))} onChange={(v) => void change({ depthWiggleViews: v })} options={[[2, '2 views'], [3, '3 views'], [4, '4 views']]}
            say="How many viewpoints it jumps between." />
          <Slider id="panel3-wspeed" name="Jumps" hint="per second" min={3} max={8} step={0.5} value={p.depthWiggleSpeed ?? 5} onChange={amount('depthWiggleSpeed')} fmt={(v) => `${v} / s`} />
          <Slider id="panel3-depth" name="Depth" hint="near things against far ones" min={0.3} max={3} step={0.1} value={p.depthAmount ?? 1} onChange={amount('depthAmount')} />
          <Slider id="panel3-motion" name="Distance" hint="how far apart the views are" min={0.3} max={4} step={0.1} value={p.depthMotion ?? 1} onChange={amount('depthMotion')} />
          {autoSwitch}
          {props.saveWiggle && (
            <button type="button" className="btn btn-sm" disabled={props.saveWiggle.busy || !props.saveWiggle.ready} onClick={props.saveWiggle.run}
              title={props.saveWiggle.ready ? 'Saves this wiggle as a looping GIF in the same folder' : 'Needs the 3D on this picture'}>
              {props.saveWiggle.busy ? 'Saving the wiggle…' : `Save wiggle as GIF · about ${props.saveWiggle.mb} MB`}
            </button>
          )}
          <More>
            <Seg label="Direction" quiet value={p.depthWiggleDir ?? 'side'} onChange={(v) => void change({ depthWiggleDir: v })} options={[['side', 'Sideways'], ['updown', 'Up, down'], ['diagonal', 'Diagonal']]}
              say="Which way the viewpoint moves." />
            <Seg label="Wiggle order" quiet value={p.depthWiggleOrder === 'round' ? 'round' : 'bounce'} onChange={(v) => void change({ depthWiggleOrder: v })} options={[['bounce', 'Back and forth'], ['round', 'Round']]}
              say="1-2-3-2-1, or 1-2-3-1-2-3." />
            <Seg label="GIF width" quiet value={p.depthWiggleGifWidth === 480 || p.depthWiggleGifWidth === 800 ? p.depthWiggleGifWidth : 640} onChange={(v) => void change({ depthWiggleGifWidth: v })}
              options={[[480, '480 px'], [640, '640 px'], [800, '800 px']]} say="The saved GIF's width. Bigger is sharper, and a larger file." />
            <Switch on={!!p.depthWiggleSmooth} name="Smooth step" hint="a short glide into each view" onChange={(v) => void change({ depthWiggleSmooth: v })} />
          </More>
        </>
      ) : move !== 'still' && (
        <>
          {moving ? <Slider id="panel3-depth" name="Depth" hint={`for videos and GIFs`} min={0.2} max={3} step={0.1} value={p.depthMovingAmount ?? 0.6} onChange={amount('depthMovingAmount')} />
            : <Slider id="panel3-depth" name="Depth" hint="near things against far ones" min={0.3} max={3} step={0.1} value={p.depthAmount ?? 1} onChange={amount('depthAmount')} />}
          {move === 'self' && <Slider id="panel3-motion" name="Distance" hint="how far the camera goes" min={0.3} max={4} step={0.1} value={p.depthMotion ?? 1} onChange={amount('depthMotion')} />}
          {move === 'self' && <Slider id="panel3-speed" name="Speed" hint="of the camera" min={0.25} max={20} step={0.05} value={p.depthSpeed ?? 1} onChange={amount('depthSpeed')} />}
          {move === 'mouse' && <Slider id="panel3-react" name="Reaction" hint="higher: you move the mouse less" min={0.3} max={3} step={0.1} value={p.depthReact ?? 1} onChange={amount('depthReact')} />}
          {!moving && autoSwitch}
        </>
      )}
    </section>
  );

  // ---- effects ----
  const details: Record<Effect, ReactNode> = {
    lift: (
      <>
        <Slider id="panel3-lift" name="Amount" hint="how far forward" min={0.3} max={3} step={0.1} value={p.depthLiftAmount ?? 1} onChange={amount('depthLiftAmount')} />
        {props.saveSubject && <button type="button" className="btn btn-sm" disabled={props.saveSubject.busy} onClick={props.saveSubject.run}
          title="Saves the subject cut out (a PNG with a transparent background) next to the original">{props.saveSubject.busy ? 'Saving the subject…' : 'Save subject as PNG'}</button>}
      </>
    ),
    focus: (
      <>
        <Seg label="Focus on" quiet value={p.depthFocusOn ?? 'subject'} onChange={(v) => void change({ depthFocusOn: v })} options={[['subject', 'Subject'], ['face', 'Face'], ['mouse', 'Mouse']]}
          say="What stays sharp: the subject, the biggest face, or what is under the mouse." />
        <Slider id="panel3-blur" name="Blur" hint="how soft the rest gets" min={0} max={1} step={0.05} value={p.depthFocusBlur ?? 0.4} onChange={amount('depthFocusBlur')} />
        <Seg label="Focus pull" quiet value={p.depthFocusPull ?? 'off'} onChange={(v) => void change({ depthFocusPull: v })} options={[['off', 'Still'], ['start', 'Pull once'], ['swing', 'Back, forth']]}
          say="Moves the sharp part from the background to the subject, as in films." />
        {(p.depthFocusPull ?? 'off') !== 'off' && <Slider id="panel3-pull" name="Pull time" hint="how long one takes" min={0.5} max={3} step={0.1} value={p.depthFocusPullSec ?? 1.5} onChange={amount('depthFocusPullSec')} fmt={(v) => `${v.toFixed(1)} s`} />}
        <More>
          <Slider id="panel3-range" name="Sharp range" hint="how deep the sharp part is" min={0} max={1} step={0.05} value={p.depthFocusRange ?? 0.3} onChange={amount('depthFocusRange')} />
          <Switch on={!!p.depthFocusRound} name="Round lights" hint="lights bloom into discs" onChange={(v) => void change({ depthFocusRound: v })} />
          <Switch on={!!p.depthFocusMini} name="Miniature" hint="things look like toys" title="A sharp band across the middle, top and bottom blurred" onChange={(v) => void change({ depthFocusMini: v })} />
        </More>
      </>
    ),
    only: <p className="say">{W.subjectOnly.text}</p>,
    border: (
      <>
        <ReleaseSlider id="panel3-bsize" name="Size" hint="used when you let go" min={0.04} max={0.15} step={0.01} value={p.depthBorderSize ?? 0.08} onChange={amount('depthBorderSize')} />
        <Seg label="Use the border for" quiet value={p.depthBorderUse === 'moves' ? 'moves' : 'zoom'} onChange={(v) => void change({ depthBorderUse: v })} options={[['zoom', 'Less zoom'], ['moves', 'Bigger moves']]}
          say="Less zoom keeps your framing. Bigger moves: the camera goes up to 3 times as far." />
      </>
    ),
    beat: (
      <>
        <Seg label="Each beat" quiet value={p.depthBeatKind ?? 'push'} onChange={(v) => void change({ depthBeatKind: v })} options={[['push', 'Small push in'], ['bounce', 'Little bounce']]} say="What the picture does on each beat of the music." />
        <Slider id="panel3-beat" name="Strength" hint="of each beat" min={0.2} max={3} step={0.1} value={p.depthBeatAmount ?? 1} onChange={amount('depthBeatAmount')} />
      </>
    ),
  };
  const effect = (e: (typeof EFFECTS)[number]) => {
    const isOn = !!p[e.key];
    const isOpen = open === e.id;
    return (
      <div key={e.id} className={`fx3${isOpen ? ' open' : ''}`} data-effect={e.id}>
        <Switch on={isOn} name={e.name} hint={e.id === 'beat' && isOn && props.bpm ? `${Math.round(props.bpm)} beats a minute` : e.hint} title={e.text}
          onChange={(v) => {
            void change(v ? here({ [e.key]: v }) : { [e.key]: v });
            setOpen(v ? e.id : isOpen ? null : open);
          }}>
          <button type="button" className="chev3" aria-expanded={isOpen} aria-label={`${e.name}: its settings`} onClick={() => setOpen(isOpen ? null : e.id)}>
            <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true"><path d="m2 4 4 4 4-4" fill="none" stroke="currentColor" strokeWidth="1.6" /></svg>
          </button>
        </Switch>
        {isOpen && <div className="det3">{details[e.id]}</div>}
      </div>
    );
  };
  const effectsPart = <section>{EFFECTS.map(effect)}</section>;

  // ---- edges ----
  const edges = edgesOf(p);
  const behind = behindOf(p, fill);
  const soft = edgesSetting(p.depthEdges);
  const softAuto = autoSoft(depthSetup()?.model ?? (p.depthModel || 'da3-mono-large'));
  const edgesPart = (
    <section>
      <h3>Edges</h3>
      <Seg label="Edges" quiet value={edges} onChange={(v) => void change({ ...EDGES[v], depthOff: false })} options={[['soft', 'Soft'], ['outline', 'Outline'], ['crisp', 'Crisp']]} say={EDGE_SAYS[edges]} />
      {edges === 'outline' && <ReleaseSlider id="panel3-estrength" name="Strength" hint="used when you let go" min={0.2} max={1} step={0.05} value={edgesStrength(p.depthEdgesStrength)} onChange={amount('depthEdgesStrength')} />}
      {edges !== 'crisp' && (
        <>
          <ReleaseSlider id="panel3-soft" name="Softness" hint="used when you let go" min={0.25} max={2} step={0.05} value={soft ?? softAuto} onChange={amount('depthEdges')} fmt={(v) => (soft == null && v === softAuto ? 'Automatic' : percent(v))} />
          {soft != null && <button type="button" className="link more3" onClick={() => void change({ depthEdges: 0 })}>Automatic softness</button>}
        </>
      )}
      <h3 className="next3">Behind the subject</h3>
      <Seg label="Behind the subject" quiet value={behind} onChange={(v) => void change({ ...BEHIND[v], depthOff: false })}
        options={[['stretch', 'Stretch'], ['fill', 'Fill in'], ['fine', 'Fill in, finer', fill ? undefined : 'Needs MI-GAN or LaMa as the background fill (Models…)']]} say={BEHIND_SAYS[behind]} />
      {!fill && <p className="say">“Finer” needs MI-GAN or LaMa: pick one under <button type="button" className="link" onClick={() => go('models')}>Models…</button></p>}
    </section>
  );

  // ---- a video or GIF ----
  const videoPart = moving && (
    <section>
      <h3>This {moving.thing}</h3>
      <p className="say">{moving.has ?? `Every frame is worked out once, then it plays in 3D. You pick what it gets.`}</p>
      {moving.prepare && <button type="button" className="btn btn-primary wide3" disabled={moving.prepare.disabled} onClick={moving.prepare.onSelect}>{moving.prepare.label}</button>}
      {moving.prepare?.hint && <p className="say">{moving.prepare.hint}</p>}
      <h3 className="next3">Effects</h3>
      {EFFECTS.filter((e) => e.id === 'beat').map(effect)}
      <p className="say">Lift-off and the others are picked for each {moving.thing} when it is prepared.</p>
    </section>
  );

  const realPart = (
    <section>
      <div className="note3">
        Real 3D builds its own scene of the picture, so Effects and Edges don't show in it. A new one begins after about 5 seconds on a picture and takes 10 to 35 seconds; leaving the picture stops it.
        <button type="button" className="link" onClick={() => void change({ depthSharp: false })}>Turn Real 3D off</button>
      </div>
    </section>
  );
  const real = !!p.depthSharp && !moving;
  const count = EFFECTS.filter((e) => p[e.key]).length;
  const tabs: [Tab, string, number?][] = moving ? [['move', 'Movement'], ['video', `This ${moving.thing}`]] : [['move', 'Movement'], ['effects', 'Effects', count], ['edges', 'Edges']];
  const showCam = tried ?? cam;

  return (
    <aside ref={box} className={`panel-3d${on || moving ? '' : ' off'}`} aria-label="3D" style={{ '--foot': `${foot}px` } as CSSProperties}
      onPointerDown={(e) => e.stopPropagation()} onDoubleClick={(e) => e.stopPropagation()} onContextMenu={(e) => e.stopPropagation()}>
      <header>
        <b>3D</b>
        <button type="button" role="switch" aria-checked={on} aria-label="3D" className="sw3 big" onClick={switch3d}
          title={on ? `3D off for now (everything stays as it is set)` : moving ? 'Lets videos and GIFs move in 3D' : '3D on, as you last had it'} />
        <span className="grow" />
        <button type="button" className="btn btn-sm glass" disabled={!steps} onClick={() => void undo()} title="Takes back your last change here">Undo</button>
        <button type="button" className={`btn btn-sm glass${holding ? ' accent' : ''}`} title="Hold it down: the picture as it was when you opened this menu" data-hold=""
          onPointerDown={(e) => { if (e.button === 0) hold(); }}
          onKeyDown={(e) => { if ((e.key === ' ' || e.key === 'Enter') && !e.repeat) { e.preventDefault(); e.stopPropagation(); hold(); } }}
          onKeyUp={letGo} onBlur={letGo}>Hold: before</button>
        <button type="button" className="btn btn-icon btn-sm glass" aria-label="Close the 3D menu" title="Close (Esc)" onClick={props.onClose}><CloseIcon size={12} /></button>
      </header>
      {noDepth && page !== 'models' && <p className="need3">{noDepth}</p>}
      <div className="body3">
        {page === 'motions' ? (
          <section><MotionPicker value={cam} onTry={(c) => tryIt(c, c != null)} skip={moving ? ['smart'] : undefined} onPick={(c) => void change(here({ ...MOVES.self, ...cameraSet(c) }))} /></section>
        ) : page === 'models' ? (
          <section className="models3">
            <h3>Depth</h3><p className="say">How near or far each part of the picture is. Everything in 3D uses it.</p><DepthModelChoice />
            <h3 className="next3">Subject outline</h3><p className="say">Finds the subject, for Lift-off, Subject only, Outline edges, filling in and Focus.</p><SubjectModelChoice />
            <h3 className="next3">Background fill</h3><p className="say">Paints what is hidden, for “Fill in”, Crisp edges and Border fill.</p><InpaintModelChoice />
            <button type="button" className="link more3" onClick={() => { props.onClose(); openSettings('ai', 'settings-3d'); }}>Speed tests and saved 3D data…</button>
          </section>
        ) : (
          <>
            {/* (The looks are for pictures: what a video has is picked when it is prepared.) */}
            {!moving && looksPart}
            {real ? <>{realPart}{movePart}</> : (
              <>
                <div className="tabs3" role="tablist">
                  {tabs.map(([id, name, n]) => (
                    <button key={id} type="button" role="tab" aria-selected={shownTab === id} data-tab3={id} className={shownTab === id ? 'on' : ''} onClick={() => setTab(id)}>{name}{n ? <i>{n}</i> : null}</button>
                  ))}
                </div>
                <div className="fix3">{unseen && <p className="need3">You see {unseen} once the picture moves: <button type="button" className="link" onClick={() => setMove('self')}>let it move</button></p>}{shownTab === 'move' ? movePart : shownTab === 'effects' ? effectsPart : shownTab === 'edges' ? edgesPart : videoPart}</div>
              </>
            )}
          </>
        )}
      </div>
      {page === 'motions' && <p className="why3"><b>{motionWords(showCam).name}.</b> {motionWords(showCam).text}</p>}
      <footer>
        {page ? <button type="button" className="btn btn-sm glass" onClick={() => go('')}>‹ Back</button>
          : <button type="button" className="btn btn-sm glass" title="Which models work out the depth, the outline and the fill" onClick={() => go('models')}>Models…</button>}
        <span className="grow" />
        {page === 'motions' ? <span className="faint">Point to try, click to keep</span>
          : !page && now && !moving && <button type="button" className="btn btn-sm glass" title={`Everything back to how “${now.name}” is`} onClick={() => {
            const set = lookReset(p, now.id, fill);
            if (set) void change({ ...set, depthOff: false });
          }}>Reset this look</button>}
      </footer>
    </aside>
  );
}
