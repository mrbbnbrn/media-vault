// The 3D settings window (the viewer's 3D ▾ menu, and Settings → AI & 3D):
// every 3D choice with its amounts. The motion (the shape the camera follows, how
// far and how fast, the mouse, GIFs and videos, the beat), the subject, the 3D
// looks (Focus, Border fill, Wiggle), and which models work it all out, on tabs;
// the amounts of an effect that is off are folded away. The
// choices' names and explanations are threedwords.ts', the same as in the menu.
// Every row says what it does (the test in screens/Settings.test.tsx checks it).

import { createContext, useContext, useEffect, useRef, useState, type ChangeEvent, type KeyboardEvent, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import type { ViewerSettings } from '../api';
import { autoSoft, depthPack, depthSetup, edgesSetting, MOTION_LABELS, MOTION_SHAPES, motionChoice, NO_DEPTH_PACK, shapeOutline, type MotionChoice } from '../depth';
import { saveViewerPrefs } from '../prefs';
import { DepthModelChoice } from './DepthModels';
import { SubjectModelChoice } from './SubjectModels';
import { packText } from '../packs';
import { NO_SUBJECT_PACK, subjectPack } from '../subject';
import { NO_SHARP, sharpPack } from '../splat';
import { Modal } from './Dialogs';
import { InpaintModelChoice } from './InpaintModels';
import { edgesStrength } from '../layers';
import { openSettings } from '../settingslink';
import type { SettingEntry, Tab3d } from '../settingssearch';
import { WORDS_3D as W, type Words } from '../threedwords';

const CHOICES: MotionChoice[] = ['random', ...MOTION_SHAPES];
const MOTION_ABOUT: Record<MotionChoice, string> = {
  random: 'Wanders about smoothly, like moving the mouse at random.',
  circle: 'Round and round at an even pace.',
  infinity: 'Along a lying eight.',
  side: 'From side to side.',
  updown: 'Up and down.',
  diagonal: 'From corner to corner.',
  zoom: 'Towards the picture and back, resting at the still picture in between.',
  drift: 'In and out without ever stopping, with a slow sway.',
  spiral: 'Round and round, the circle slowly widening (coming closer) and narrowing.',
  pendulum: 'Swings along an arc.',
};

/** A tiny drawing of the shape, so the choice is easy to see. */
function ShapeIcon({ shape }: { shape: MotionChoice }) {
  const W = 34;
  const H = 22;
  const line = { fill: 'none', stroke: 'currentColor', strokeWidth: 1.6, strokeLinecap: 'round', strokeLinejoin: 'round' } as const;
  if (shape === 'zoom') {
    // Nearer and back: a frame growing out of a smaller one.
    return (
      <svg width={W} height={H} viewBox={`0 0 ${W} ${H}`} aria-hidden="true">
        <rect x={13} y={8} width={8} height={6} rx={1} {...line} />
        <rect x={6} y={3} width={22} height={16} rx={2} {...line} opacity={0.55} />
      </svg>
    );
  }
  const pts = shapeOutline(shape, W, H);
  const d = pts.map((p, i) => `${i ? 'L' : 'M'}${p.x.toFixed(1)} ${p.y.toFixed(1)}`).join(' ');
  return (
    <svg width={W} height={H} viewBox={`0 0 ${W} ${H}`} aria-hidden="true">
      <path d={d} {...line} strokeWidth={shape === 'random' || shape === 'spiral' ? 1.1 : 1.6} />
    </svg>
  );
}

/**
 * A slider whose value is used once you let go of it (the mouse button or the key): these values are part of
 * what the saved 3D data is made with, so every step on the way made and saved a new set.
 */
export function useOnRelease(value: number, apply: (v: number) => void) {
  const [held, setHeld] = useState<number | null>(null);
  const last = useRef<number | null>(null);
  const letGo = () => {
    const v = last.current;
    last.current = null;
    setHeld(null);
    if (v != null && v !== value) apply(v);
  };
  return {
    value: held ?? value,
    onChange: (e: ChangeEvent<HTMLInputElement>) => {
      last.current = Number(e.target.value);
      setHeld(last.current);
    },
    onPointerUp: letGo,
    onKeyUp: letGo,
    onBlur: letGo,
  };
}

/** One setting: its name on the left, the control with its explanation under it on the right. */
function Row(props: { label?: ReactNode; htmlFor?: string; note: string; top?: boolean; children: ReactNode }) {
  const style = props.top ? { alignSelf: 'start', paddingTop: 12 } : undefined;
  return (
    <>
      {props.htmlFor ? <label htmlFor={props.htmlFor} style={style}>{props.label}</label> : <span style={style}>{props.label}</span>}
      <div className="setting3d">
        {props.children}
        <span className="note">{props.note}</span>
      </div>
    </>
  );
}

interface SliderProps { id: string; label: string; note: string; min: number; max: number; step: number; value: number; onChange: (v: number) => void; fmt?: (v: number) => string }
const percent = (v: number) => `${Math.round(v * 100)}%`;

function Slider(props: SliderProps) {
  return (
    <Row label={props.label} htmlFor={props.id} note={props.note}>
      <input id={props.id} type="range" min={props.min} max={props.max} step={props.step} value={props.value} onChange={(e) => props.onChange(Number(e.target.value))} />
      <span className="value">{(props.fmt ?? percent)(props.value)}</span>
    </Row>
  );
}

/** The same row as Slider, applied when you let go. */
function ReleaseSlider(props: SliderProps) {
  const input = useOnRelease(props.value, props.onChange);
  return (
    <Row label={props.label} htmlFor={props.id} note={props.note}>
      <input id={props.id} type="range" min={props.min} max={props.max} step={props.step} {...input} />
      <span className="value">{(props.fmt ?? percent)(input.value)}</span>
    </Row>
  );
}

/** A row of choices (one of them on). */
function Seg<T extends string | number>(props: { label: string; value: T; options: [T, string][]; onChange: (v: T) => void; note: string }) {
  return (
    <Row label={props.label} note={props.note}>
      <span role="radiogroup" aria-label={props.label} className="seg">
        {props.options.map(([v, text]) => (
          <button key={String(v)} type="button" role="radio" aria-checked={props.value === v} className={props.value === v ? 'on' : ''}
            onClick={() => props.onChange(v)}>{text}</button>
        ))}
      </span>
    </Row>
  );
}

/** A switch. */
function Check(props: { checked: boolean; label: string; note: string; onChange: (on: boolean) => void }) {
  return (
    <Row note={props.note}>
      <label className="check">
        <input type="checkbox" checked={props.checked} onChange={(e) => props.onChange(e.target.checked)} /> {props.label}
      </label>
    </Row>
  );
}

/** One of the 3D choices of the 3D ▾ menu, in the same words. */
const Choice = (props: { of: Words; on: boolean | undefined; onChange: (on: boolean) => void }) => (
  <Check checked={!!props.on} label={props.of.name} note={props.of.text} onChange={props.onChange} />
);

/** The search looks for something in the window: nothing is folded away then. */
const Unfolded = createContext(false);

/** The amounts of an effect: shown while it is on, else one click away. */
function Amounts({ on, children }: { on: boolean | undefined; children: ReactNode }) {
  const all = useContext(Unfolded);
  const [open, setOpen] = useState(all);
  if (on || open) return <>{children}</>;
  return (
    <>
      <span />
      <div><button type="button" className="link amounts3d" aria-expanded={false} onClick={() => setOpen(true)}>Show its settings</button></div>
    </>
  );
}

/** The tabs, with what each is for. */
const TABS: { id: Tab3d; name: string; note: string }[] = [
  { id: 'motion', name: 'Motion', note: 'For pictures, and for GIFs and videos that are prepared.' },
  { id: 'subject', name: 'Subject', note: 'For still pictures. Works with or without the motion and the mouse.' },
  { id: 'edges', name: 'Edges and layers', note: 'For still pictures.' },
  { id: 'focus', name: 'Focus', note: 'For still pictures. Flat ones (documents, screenshots) are left as they are.' },
  { id: 'wiggle', name: 'Wiggle', note: 'For still pictures.' },
  { id: 'models', name: 'Models', note: 'What works it out. Speed tests are in Settings → AI & 3D.' },
];
/** The tab it was last on (until the app closes). */
let lastTab: Tab3d = 'motion';

/** Focus, for still pictures (docs/picture-3d-looks-plan.md). */
function FocusSettings({ prefs }: { prefs: ViewerSettings }) {
  const set = saveViewerPrefs;
  return (
    <>
      <Choice of={W.focus} on={prefs.depthFocus} onChange={(v) => set({ depthFocus: v })} />
      <Amounts on={prefs.depthFocus}>
      <Seg label="Focus on" value={prefs.depthFocusOn ?? 'subject'} onChange={(v) => set({ depthFocusOn: v })}
        options={[['subject', 'The subject'], ['mouse', 'Under the mouse'], ['face', 'The biggest face']]}
        note="What stays sharp. The subject needs the outline model (else the middle of the picture); the biggest face needs the picture's face data (else the subject)." />
      <Seg label="Focus pull" value={prefs.depthFocusPull ?? 'off'} onChange={(v) => set({ depthFocusPull: v })}
        options={[['off', 'Off'], ['start', 'Background → subject'], ['swing', 'Back and forth']]}
        note="Moves the sharp part like a film camera: once when the picture comes, or over and over." />
      <Slider id="dp-pull" label="Pull time" note="How long one focus pull takes." min={0.5} max={3} step={0.1}
        value={prefs.depthFocusPullSec ?? 1.5} onChange={(v) => set({ depthFocusPullSec: v })} fmt={(v) => `${v.toFixed(1)} s`} />
      <Slider id="dp-blur" label="Blur strength" note="How soft the out-of-focus parts get." min={0} max={1} step={0.05}
        value={prefs.depthFocusBlur ?? 0.4} onChange={(v) => set({ depthFocusBlur: v })} />
      <Slider id="dp-range" label="Sharp depth range" note="How deep the sharp zone is: low = only the focus is sharp, high = more of the picture." min={0} max={1} step={0.05}
        value={prefs.depthFocusRange ?? 0.3} onChange={(v) => set({ depthFocusRange: v })} />
      <Check checked={!!prefs.depthFocusRound} label="Round lights" onChange={(v) => set({ depthFocusRound: v })}
        note="Bright spots in the blur bloom into soft discs, the lens look. A little slower." />
      <Check checked={!!prefs.depthFocusMini} label="Miniature" onChange={(v) => set({ depthFocusMini: v })}
        note="A sharp band across the middle, top and bottom blurred: things look like toys (the depth isn't used for this one)." />
      </Amounts>
    </>
  );
}

/** Wiggle, for still pictures. */
function WiggleSettings({ prefs }: { prefs: ViewerSettings }) {
  const set = saveViewerPrefs;
  return (
    <>
      <Choice of={W.wiggle} on={prefs.depthWiggle} onChange={(v) => set({ depthWiggle: v })} />
      <Amounts on={prefs.depthWiggle}>
      <Seg label="Views" value={Math.min(4, Math.max(2, prefs.depthWiggleViews ?? 3))} onChange={(v) => set({ depthWiggleViews: v })}
        options={[[2, '2'], [3, '3'], [4, '4']]} note="How many viewpoints it jumps between. How far apart they are follows Motion amount and 3D depth." />
      <Slider id="dp-wspeed" label="Wiggle speed" min={3} max={8} step={0.5}
        value={prefs.depthWiggleSpeed ?? 5} onChange={(v) => set({ depthWiggleSpeed: v })} fmt={(v) => `${v} / s`}
        note="Jumps per second. At most 8: faster would flash." />
      <Seg label="Wiggle order" value={prefs.depthWiggleOrder === 'round' ? 'round' : 'bounce'} onChange={(v) => set({ depthWiggleOrder: v })}
        options={[['bounce', 'Back and forth'], ['round', 'Round']]} note="Back and forth: 1-2-3-2-1. Round: 1-2-3-1-2-3." />
      <Seg label="Direction" value={prefs.depthWiggleDir ?? 'side'} onChange={(v) => set({ depthWiggleDir: v })}
        options={[['side', 'Sideways'], ['updown', 'Up and down'], ['diagonal', 'Diagonal']]} note="Which way the viewpoint moves." />
      <Check checked={!!prefs.depthWiggleSmooth} label="Smooth step" onChange={(v) => set({ depthWiggleSmooth: v })}
        note="A short glide into each view instead of a hard jump." />
      <Seg label="GIF width" value={prefs.depthWiggleGifWidth === 480 || prefs.depthWiggleGifWidth === 800 ? prefs.depthWiggleGifWidth : 640}
        onChange={(v) => set({ depthWiggleGifWidth: v })} options={[[480, '480 px'], [640, '640 px'], [800, '800 px']]}
        note="The saved GIF's width. Bigger = sharper and a larger file (the 3D ▾ entry shows about how big)." />
      </Amounts>
    </>
  );
}

/** How much the depth map is softened (sharper shows a good model's detail; softer stretches more smoothly). */
function SoftnessSlider({ prefs }: { prefs: ViewerSettings }) {
  const set = edgesSetting(prefs.depthEdges);
  const auto = autoSoft(depthSetup()?.model ?? (prefs.depthModel || 'da3-mono-large'));
  const input = useOnRelease(set ?? auto, (v) => saveViewerPrefs({ depthEdges: v }));
  return (
    <Row label="Depth softness" htmlFor="dp-edges"
      note="Sharp: people and objects stand out more cleanly, the background stretches a little more at their edges. Soft: smoother, less detail. Used when you let go of the slider: each picture's depth is then worked out again.">
      <span className="faint" style={{ fontSize: 12 }}>Sharp</span>
      <input id="dp-edges" type="range" min={0.25} max={2} step={0.05} {...input} />
      <span className="faint" style={{ fontSize: 12 }}>Soft</span>
      {set == null ? <span className="value" style={{ minWidth: 64 }}>Automatic</span>
        : <button type="button" className="btn btn-sm" style={{ minWidth: 64 }} onClick={() => saveViewerPrefs({ depthEdges: 0 })}>Automatic</button>}
    </Row>
  );
}

/** `find`: opened by the settings search for this one: its tab, with nothing folded away. */
export function DepthSettingsDialog({ prefs, onClose, find }: { prefs: ViewerSettings; onClose: () => void; find?: SettingEntry }) {
  const [tab, setTab] = useState<Tab3d>(find?.tab ?? lastTab);
  lastTab = tab;
  const tabKeys = (e: KeyboardEvent<HTMLElement>) => {
    const by = e.key === 'ArrowRight' ? 1 : e.key === 'ArrowLeft' ? -1 : 0;
    if (!by) return;
    e.preventDefault();
    const i = (TABS.findIndex((t) => t.id === tab) + by + TABS.length) % TABS.length;
    setTab(TABS[i].id);
    (e.currentTarget.children[i] as HTMLElement | undefined)?.focus();
  };
  const shape = motionChoice(prefs.depthShape);
  // What is missing for the depth and the subject effects, if anything (asked anew each time the window opens).
  const [noDepth, setNoDepth] = useState<string | null>(null);
  const [noSubject, setNoSubject] = useState<string | null>(null);
  const [noSharp, setNoSharp] = useState<string | null>(null);
  useEffect(() => {
    let alive = true;
    depthPack(true).then((i) => alive && setNoDepth(i && !i.available ? packText(i.problem, NO_DEPTH_PACK) : null));
    subjectPack(true).then((i) => alive && setNoSubject(i && !i.available ? packText(i.problem, NO_SUBJECT_PACK) : null));
    sharpPack(true).then((i) => alive && setNoSharp(i && !i.available ? i.problem : null));
    return () => {
      alive = false;
    };
  }, []);
  const set = saveViewerPrefs;
  // Drawn over the whole window: inside the viewer's top bar it would fade away with the controls.
  return createPortal(
    <Modal title="3D settings" onClose={onClose} wide>
      <div className="muted" style={{ fontSize: 13, lineHeight: 1.6 }}>
        {noDepth ?? 'The switches are also in the viewer’s 3D ▾ menu. Everything is worked out offline, once per picture, and saved in the vault (encrypted).'}
      </div>
      <div role="tablist" aria-label="3D settings" className="seg tabs3d" onKeyDown={tabKeys}>
        {TABS.map((t) => (
          <button key={t.id} type="button" role="tab" aria-selected={tab === t.id} tabIndex={tab === t.id ? 0 : -1} data-tab={t.id}
            className={tab === t.id ? 'on' : ''} onClick={() => setTab(t.id)}>{t.name}</button>
        ))}
      </div>
      <Unfolded.Provider value={!!find}>
      <div role="tabpanel" aria-label={TABS.find((t) => t.id === tab)!.name} className="panel3d" key={tab}>
      <span className="faint" style={{ fontSize: 12 }}>{(tab === 'subject' && noSubject) || TABS.find((t) => t.id === tab)!.note}</span>
      <div className="form-grid">
        {tab === 'motion' && <>
        <Choice of={W.motion} on={prefs.depthAuto} onChange={(v) => set({ depthAuto: v })} />
        {/* (Wiggle uses the amount too.) */}
        <Amounts on={prefs.depthAuto || prefs.depthWiggle}>
        <Row label="Motion shape" top note={MOTION_ABOUT[shape]}>
          <div role="radiogroup" aria-label="Motion shape" className="shape-pick">
            {CHOICES.map((c) => (
              <button key={c} type="button" role="radio" aria-checked={shape === c} className={shape === c ? 'on' : ''} title={MOTION_ABOUT[c]} onClick={() => set({ depthShape: c })}>
                <ShapeIcon shape={c} />
                <span>{MOTION_LABELS[c]}</span>
              </button>
            ))}
          </div>
        </Row>
        <Choice of={W.smart} on={prefs.depthSmart} onChange={(v) => set({ depthSmart: v })} />
        <Slider id="dp-motion" label="Motion amount" note="How far the pictures move." min={0.3} max={4} step={0.1}
          value={prefs.depthMotion ?? 1} onChange={(v) => set({ depthMotion: v })} />
        <Slider id="dp-speed" label="Motion speed" note="How fast the camera goes round (100% = once round in 9 seconds)."
          min={0.25} max={20} step={0.05} value={prefs.depthSpeed ?? 1} onChange={(v) => set({ depthSpeed: v })} />
        </Amounts>
        <Choice of={W.mouse} on={prefs.depthMouse} onChange={(v) => set({ depthMouse: v })} />
        <Amounts on={prefs.depthMouse}>
        <Slider id="dp-react" label="Mouse reaction" note="Higher = you move the mouse less for the picture to lean all the way."
          min={0.3} max={3} step={0.1} value={prefs.depthReact ?? 1} onChange={(v) => set({ depthReact: v })} />
        </Amounts>
        <Slider id="dp-depth" label="3D depth" note="How strongly near things move against far ones, for the gentle motion and the mouse." min={0.3} max={3} step={0.1}
          value={prefs.depthAmount ?? 1} onChange={(v) => set({ depthAmount: v })} />
        <Choice of={W.auto} on={prefs.depthAutoAmount} onChange={(v) => set({ depthAutoAmount: v })} />
        <Choice of={W.moving} on={prefs.depthMoving} onChange={(v) => set({ depthMoving: v })} />
        <Amounts on={prefs.depthMoving}>
        <Slider id="dp-moving" label="GIF and video depth" note="The same for GIFs and videos, separate from pictures. Their other effects are ticked in their Prepare 3D window." min={0.2} max={3} step={0.1}
          value={prefs.depthMovingAmount ?? 0.6} onChange={(v) => set({ depthMovingAmount: v })} />
        </Amounts>
        <Choice of={W.beat} on={prefs.depthBeat} onChange={(v) => set({ depthBeat: v })} />
        <Amounts on={prefs.depthBeat}>
        <Seg label="Each beat" value={prefs.depthBeatKind ?? 'push'} onChange={(v) => set({ depthBeatKind: v })}
          options={[['push', 'Small push in'], ['bounce', 'Little bounce']]} note="What the picture does on each beat." />
        <Slider id="dp-beat" label="Beat strength" note="How strong each push or bounce is." min={0.2} max={3} step={0.1}
          value={prefs.depthBeatAmount ?? 1} onChange={(v) => set({ depthBeatAmount: v })} />
        </Amounts>
        </>}

        {tab === 'subject' && <>
        <Choice of={W.lift} on={prefs.depthLift} onChange={(v) => set({ depthLift: v })} />
        <Amounts on={prefs.depthLift}>
        <Slider id="dp-lift" label="Lift-off amount" note="How far the subject comes forward (100% = about 3.5% bigger)." min={0.3} max={3} step={0.1}
          value={prefs.depthLiftAmount ?? 1} onChange={(v) => set({ depthLiftAmount: v })} />
        </Amounts>
        <Choice of={W.subjectOnly} on={prefs.depthSubjectOnly} onChange={(v) => set({ depthSubjectOnly: v })} />
        </>}

        {tab === 'edges' && <>
        <Choice of={W.crisp} on={prefs.depthCrisp} onChange={(v) => set({ depthCrisp: v })} />
        <SoftnessSlider prefs={prefs} />
        <Choice of={W.edges} on={prefs.depthEdges3d} onChange={(v) => set({ depthEdges3d: v })} />
        <Amounts on={prefs.depthEdges3d}>
        <ReleaseSlider id="dp-edges3d" label="Edge strength" min={0.2} max={1} step={0.05}
          value={edgesStrength(prefs.depthEdgesStrength)} onChange={(v) => set({ depthEdgesStrength: v })}
          note="How firmly the depth follows the outline. Used when you let go of the slider." />
        </Amounts>
        <Choice of={W.layered} on={prefs.depthLayered} onChange={(v) => set({ depthLayered: v })} />
        <Choice of={W.fillSharp} on={prefs.depthFillSharp} onChange={(v) => set({ depthFillSharp: v })} />
        <Choice of={W.border} on={prefs.depthBorder} onChange={(v) => set({ depthBorder: v })} />
        <Amounts on={prefs.depthBorder}>
        <ReleaseSlider id="dp-bsize" label="Border size" min={0.04} max={0.15} step={0.01}
          value={prefs.depthBorderSize ?? 0.08} onChange={(v) => set({ depthBorderSize: v })}
          note="How much is painted around the picture (share of its short side). Used when you let go of the slider; each size is painted once per picture." />
        <Seg label="Use the border for" value={prefs.depthBorderUse === 'moves' ? 'moves' : 'zoom'} onChange={(v) => set({ depthBorderUse: v })}
          options={[['zoom', 'Less zoom'], ['moves', 'Bigger moves']]}
          note="Less zoom: your framing is kept while it moves. Bigger moves: the camera goes up to 3 times as far." />
        </Amounts>
        </>}

        {tab === 'focus' && <FocusSettings prefs={prefs} />}
        {tab === 'wiggle' && <WiggleSettings prefs={prefs} />}

        {tab === 'models' && <>
        <Choice of={W.sharp} on={prefs.depthSharp} onChange={(v) => set({ depthSharp: v })} />
        {noSharp && <Row note={NO_SHARP}><span className="depth-model-problem">{noSharp}</span></Row>}
        <Row label="Depth" top note="How near or far each part of the picture is. Everything in 3D uses it."><DepthModelChoice /></Row>
        <Row label="Subject outline" top note={`Finds the subject, for ${W.lift.name}, ${W.subjectOnly.name}, ${W.edges.name}, ${W.layered.name} and ${W.focus.name} on the subject.`}><SubjectModelChoice /></Row>
        <Row label="Background fill" top note={`Paints what is hidden, for ${W.layered.name} and ${W.border.name}.`}><InpaintModelChoice /></Row>
        </>}
      </div>
      </div>
      </Unfolded.Provider>
      <div className="row" style={{ justifyContent: 'space-between' }}>
        {/* Speed tests, saved 3D data and the rest: Settings → AI & 3D. */}
        <button type="button" className="link" onClick={() => { onClose(); openSettings('ai', 'settings-3d'); }}>Saved 3D data and speed tests…</button>
        <button type="button" className="btn btn-primary" onClick={onClose}>Done</button>
      </div>
    </Modal>,
    document.body,
  );
}
