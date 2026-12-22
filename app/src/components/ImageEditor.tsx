// The picture editor (still pictures in the vault): crop (free or a fixed
// shape), straighten, turn, flip, and light and colour, with a live preview.
// "Save as copy" makes a new picture next to the original at full size (the
// original never changes; Ctrl+Z takes the copy away again). When only turned,
// the rotation can instead be saved to the original as before (Player.tsx,
// rotatesave.ts). The sums are in imageedit.ts.

import { errText } from '../text';
import { bitmapOffThread } from '../picturecache';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { api } from '../api';
import {
  adjustPixels, ASPECTS, aspectRatio, clampAngle, dragCrop, editedName, editMatrix, fitAspect, frameSize, FULL, hasAdjust,
  isRotationOnly, isUnchanged, MAX_ANGLE, mul, NO_ADJUST, NO_EDIT, outputSize, turnEdit, type Adjust, type Aspect, type Edit, type Handle, type Matrix, sharpScales,
} from '../imageedit';
import type { PlayItem } from '../media';
import { savedNextTo } from '../vieweractions';
import { saveWay, type Quarter } from '../rotation';
import { CloseIcon, FlipIcon, RotateIcon } from './Icons';
import { useLayer } from '../keylayers';
import { isRedoKey } from '../undo';
import { onVaultClosed } from '../vaultclosed';

/** Biggest picture the window can draw in one piece. */
const MAX_SIDE = 16384;
const MAX_PIXELS = 268_000_000;
/** The preview is drawn from a copy this big on its long side. */
const PREVIEW_SIDE = 1600;

const SLIDERS: { key: keyof Adjust; label: string; min: number }[] = [
  { key: 'brightness', label: 'Brightness', min: -100 },
  { key: 'contrast', label: 'Contrast', min: -100 },
  { key: 'saturation', label: 'Saturation', min: -100 },
  { key: 'warmth', label: 'Warmth', min: -100 },
  { key: 'sharpness', label: 'Sharpness', min: 0 },
];
const HANDLES: Handle[] = ['nw', 'n', 'ne', 'e', 'se', 's', 'sw', 'w'];

/** Edits left without saving (Esc, Cancel, back), by picture: offered when its editor opens again. Only the sums, never the picture. */
const unsaved = new Map<string, { edit: Edit; W: number; H: number }>();
const MOST_UNSAVED = 20;
onVaultClosed(() => unsaved.clear());

/** Changes of the same kind this close together (a slider being dragged) are one step of Ctrl+Z (ms). */
const ONE_STEP_MS = 800;

export function ImageEditor(props: {
  item: PlayItem;
  /** Opened with R / Shift+R: starts turned this way. */
  startQuarter?: Quarter;
  onClose: () => void;
  /** `made`: the new picture's number, to open it. */
  onMessage: (text: string, made?: number[]) => void;
  /** A copy was saved (Ctrl+Z in the viewer can take it away again). */
  onSaved?: () => void;
  /** Keep the rotation in the original file instead (the old "Save rotation"). */
  onSaveRotation: (quarter: Quarter) => void;
}) {
  const { item } = props;
  const [edit, setEditNow] = useState<Edit>(NO_EDIT);
  // ---- Ctrl+Z / Ctrl+Y in the editor, and what is kept when it closes unsaved ----
  const now = useRef<Edit>(NO_EDIT);
  /** What it opened with (turned already when opened with R). */
  const opened = useRef<Edit>(NO_EDIT);
  const steps = useRef<{ back: Edit[]; on: Edit[]; kind: string; at: number }>({ back: [], on: [], kind: '', at: 0 });
  const put = (e: Edit) => {
    now.current = e;
    setEditNow(e);
  };
  /** Every change goes through here; `kind`: a drag's many small ones are one step. */
  const setEdit = (f: (e: Edit) => Edit, kind = '') => {
    const s = steps.current;
    const next = f(now.current);
    if (JSON.stringify(next) === JSON.stringify(now.current)) return;
    const t = performance.now();
    if (!kind || kind !== s.kind || t - s.at > ONE_STEP_MS) s.back = [...s.back.slice(-99), now.current];
    Object.assign(s, { on: [], kind, at: t });
    put(next);
  };
  const step = (from: 'back' | 'on') => {
    const s = steps.current;
    const e = s[from].pop();
    if (!e) return;
    s[from === 'back' ? 'on' : 'back'].push(now.current);
    s.kind = '';
    put(e);
  };
  const [kept] = useState(() => unsaved.get(item.key) ?? null);
  const [offer, setOffer] = useState(!!kept);
  const [pic, setPic] = useState<{ full: { width: number; height: number }; small: ImageBitmap } | null>(null);
  const [loadErr, setLoadErr] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [area, setArea] = useState({ w: 0, h: 0 });
  const areaRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const W = pic?.full.width ?? item.width ?? 1;
  const H = pic?.full.height ?? item.height ?? 1;

  // The picture, upright as the viewer shows it (its own orientation applied): its size, and a
  // smaller copy for the preview, decoded and resized in the decode worker (a high-quality
  // resize on the window's thread froze the app on big photos). The file's bytes are kept
  // for saving, which happens in its own worker too (editworker.ts).
  const bytesRef = useRef<ArrayBuffer | null>(null);
  useEffect(() => {
    let alive = true;
    let got: { full: { width: number; height: number }; small: ImageBitmap } | null = null;
    (async () => {
      const r = await fetch(item.src);
      if (!r.ok) throw new Error(`couldn't read it (${r.status})`);
      const blob = await r.blob();
      bytesRef.current = await blob.arrayBuffer();
      let dims: ImageBitmap;
      try {
        dims = await createImageBitmap(blob, { imageOrientation: 'from-image' });
      } catch {
        dims = await createImageBitmap(blob);
      }
      const full = { width: dims.width, height: dims.height };
      dims.close();
      const k = Math.min(1, PREVIEW_SIDE / Math.max(full.width, full.height));
      const small = await bitmapOffThread(item.src, Math.max(1, Math.round(full.width * k)), Math.max(1, Math.round(full.height * k)));
      if (!small) throw new Error("couldn't decode it");
      got = { full, small };
      if (!alive) return;
      setPic(got);
      if (props.startQuarter) put((opened.current = turnEdit(now.current, props.startQuarter, full.width, full.height)));
      // (Its shape is another one now: the crop kept from before doesn't fit it.)
      if (kept && (kept.W !== full.width || kept.H !== full.height)) setOffer(false);
    })().catch((e) => alive && setLoadErr(`The picture couldn't be opened for editing: ${errText(e)}`));
    return () => {
      alive = false;
      got?.small.close();
      bytesRef.current = null;
    };
  }, [item.src]); // eslint-disable-line react-hooks/exhaustive-deps

  useLayoutEffect(() => {
    const el = areaRef.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setArea({ w: el.clientWidth, h: el.clientHeight }));
    ro.observe(el);
    setArea({ w: el.clientWidth, h: el.clientHeight });
    return () => ro.disconnect();
  }, []);

  // The preview shows the whole frame (turned and straightened); the crop is drawn over it.
  const frame = frameSize(W, H, edit);
  const k = area.w > 0 && area.h > 0 ? Math.min((area.w - 40) / frame.w, (area.h - 40) / frame.h) : 0;
  const cw = Math.max(1, Math.round(frame.w * k));
  const ch = Math.max(1, Math.round(frame.h * k));
  const ratio = aspectRatio(edit.aspect, frame);

  // Drawn on the next frame after a change, so dragging a slider stays smooth.
  useEffect(() => {
    const c = canvasRef.current;
    if (!c || !pic || k <= 0) return;
    const raf = requestAnimationFrame(() => {
      const dpr = window.devicePixelRatio || 1;
      c.width = Math.max(1, Math.round(cw * dpr));
      c.height = Math.max(1, Math.round(ch * dpr));
      const ctx = c.getContext('2d', { willReadFrequently: true });
      if (!ctx) return;
      ctx.setTransform(1, 0, 0, 1, 0, 0);
      ctx.clearRect(0, 0, c.width, c.height);
      ctx.imageSmoothingEnabled = true;
      ctx.imageSmoothingQuality = 'high';
      const s = pic.small;
      const m: Matrix = mul(editMatrix(W, H, { ...edit, crop: FULL }, (c.width / frame.w)), [W / s.width, 0, 0, H / s.height, 0, 0]);
      ctx.setTransform(...m);
      ctx.drawImage(s, 0, 0);
      ctx.setTransform(1, 0, 0, 1, 0, 0);
      if (hasAdjust(edit.adjust)) {
        const d = ctx.getImageData(0, 0, c.width, c.height);
        adjustPixels(d.data, c.width, c.height, edit.adjust, sharpScales(c.width, frame.w).preview);
        ctx.putImageData(d, 0, 0);
      }
    });
    return () => cancelAnimationFrame(raf);
  }, [pic, edit.quarter, edit.flipH, edit.flipV, edit.angle, edit.adjust, cw, ch]); // eslint-disable-line react-hooks/exhaustive-deps

  // ---- changes ----
  const turn = (by: number) => setEdit((e) => turnEdit(e, by, W, H));
  const setAspect = (a: Aspect) => setEdit((e) => ({ ...e, aspect: a, crop: fitAspect(aspectRatio(a, frameSize(W, H, e)), frameSize(W, H, e)) }));
  const setAngle = (a: number) => setEdit((e) => ({ ...e, angle: clampAngle(a) }), 'angle');
  const setAdjust = (key: keyof Adjust, v: number) => setEdit((e) => ({ ...e, adjust: { ...e.adjust, [key]: v } }), key);
  const reset = () => setEdit(() => NO_EDIT);
  /** Closing without saving: what you did is kept for the next time (no question). */
  const cancel = () => {
    const e = now.current;
    if (pic && JSON.stringify(e) !== JSON.stringify(opened.current) && !isUnchanged(e)) {
      unsaved.delete(item.key);
      unsaved.set(item.key, { edit: e, W, H });
      if (unsaved.size > MOST_UNSAVED) unsaved.delete(unsaved.keys().next().value!);
    } else if (!offer) unsaved.delete(item.key); // (brought back, and undone on purpose)
    props.onClose();
  };

  // R / Shift+R turn, Esc cancels (the viewer's own keys wait meanwhile).
  const keys = useRef({ turn, cancel, step, busy: false });
  keys.current = { turn, cancel, step, busy: !!busy };
  // A layer over the viewer (keylayers.ts): back cancels the edit.
  const layer = useLayer(true, { name: 'picture editor', onBack: () => !keys.current.busy && keys.current.cancel() });
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (keys.current.busy || !layer.mine()) return;
      const k = e.key.toLowerCase();
      if (k === 'escape') {
        e.preventDefault();
        e.stopPropagation();
        keys.current.cancel();
      } else if (isRedoKey(e) || ((e.ctrlKey || e.metaKey) && !e.shiftKey && k === 'z')) {
        e.preventDefault();
        e.stopPropagation();
        keys.current.step(isRedoKey(e) ? 'on' : 'back');
      } else if (k === 'r' && !e.ctrlKey && !e.altKey && !e.metaKey && !(e.target instanceof HTMLInputElement && e.target.type !== 'range')) {
        e.preventDefault();
        e.stopPropagation();
        keys.current.turn(e.shiftKey ? -1 : 1);
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, []);

  // ---- dragging the crop ----
  const startDrag = (handle: Handle) => (e: React.PointerEvent) => {
    if (e.button !== 0 || k <= 0) return;
    e.preventDefault();
    e.stopPropagation();
    const el = e.currentTarget as HTMLElement;
    el.setPointerCapture(e.pointerId);
    const x0 = e.clientX;
    const y0 = e.clientY;
    const from = edit.crop;
    const drag = `crop ${performance.now()}`;
    const f = frame;
    const r = ratio;
    const move = (ev: PointerEvent) => {
      const crop = dragCrop(from, handle, (ev.clientX - x0) / k, (ev.clientY - y0) / k, r, f, 24 / k);
      setEdit((x) => ({ ...x, crop }), drag);
    };
    const up = () => {
      el.removeEventListener('pointermove', move);
      el.removeEventListener('pointerup', up);
      el.removeEventListener('pointercancel', up);
    };
    el.addEventListener('pointermove', move);
    el.addEventListener('pointerup', up);
    el.addEventListener('pointercancel', up);
  };

  // ---- saving ----
  const way = saveWay(item.kind, item.name);
  const rotationOnly = isRotationOnly(edit) && edit.quarter !== 0;
  const losslessWay = way.way === 'jpeg' || (way.way === 'pixels' && way.mime === 'image/png');
  const canSaveRotation = rotationOnly && item.itemId != null && way.way !== 'no';
  const out = outputSize(W, H, edit);

  const saveCopy = async () => {
    if (!pic || item.itemId == null || busy) return;
    if (out.w > MAX_SIDE || out.h > MAX_SIDE || out.w * out.h > MAX_PIXELS) {
      props.onMessage(`This picture is too big to save edited here (${out.w} × ${out.h}). Try cropping it.`);
      return;
    }
    setBusy('Saving a copy…');
    // Each step goes into diagnostics.log first (sizes only), so if the window dies we know where.
    const ext0 = (item.name.match(/\.([^.]+)$/)?.[1] ?? '').toLowerCase();
    await api.diagNote(`editor save: start · picture ${W}×${H} · out ${out.w}×${out.h} · .${ext0} · turn ${edit.quarter ?? 0} · angle ${edit.angle ?? 0} · adjust ${hasAdjust(edit.adjust)}`);
    try {
      const bytes = bytesRef.current;
      if (!bytes) throw new Error("the picture isn't loaded");
      // Drawn, adjusted and encoded in a worker: the window stays free (editworker.ts).
      const made = await new Promise<{ data: ArrayBuffer; mime: string; ext: string }>((resolve, reject) => {
        const w = new Worker(new URL('../editworker.ts', import.meta.url), { type: 'module' });
        w.onmessage = (ev: MessageEvent<{ data?: ArrayBuffer; mime?: string; ext?: string; error?: string }>) => {
          w.terminate();
          if (ev.data.data) resolve({ data: ev.data.data, mime: ev.data.mime!, ext: ev.data.ext! });
          else reject(new Error(ev.data.error ?? "the picture couldn't be made"));
        };
        w.onerror = () => {
          w.terminate();
          reject(new Error("the picture couldn't be made"));
        };
        const copy = bytes.slice(0);
        w.postMessage({ bytes: copy, name: item.name, out, matrix: editMatrix(W, H, edit), adjust: edit.adjust, sharpScale: sharpScales(cw * (window.devicePixelRatio || 1), frame.w).saved }, [copy]);
      });
      const fmt = { ext: made.ext };
      await api.diagNote(`editor save: encoded ${made.data.byteLength} bytes, sending`);
      const name = editedName(item.name, fmt.ext);
      const saved = await api.addCopyBytes(item.itemId, name, new Uint8Array(made.data), out.w, out.h);
      await api.diagNote(`editor save: saved (${saved.reused ? 'already there' : 'new item'})`);
      savedNextTo(saved.reused ? [] : [saved.id], `“${name}”`);
      if (!saved.reused) props.onSaved?.();
      unsaved.delete(item.key);
      props.onMessage(saved.reused ? `“${name}” was already in this folder` : `Saved “${name}” next to the original · Ctrl+Z undoes it`, [saved.id]);
      props.onClose();
      void api.diagNote('editor save: editor closed');
    } catch (e) {
      void api.diagNote(`editor save: failed · ${errText(e)}`);
      props.onMessage(`Couldn't save the copy: ${errText(e)}`);
      setBusy(null);
    }
  };

  const cropStyle = { left: edit.crop.x * cw, top: edit.crop.y * ch, width: edit.crop.w * cw, height: edit.crop.h * ch };
  const changed = !isUnchanged(edit);

  return (
    <div className="img-editor" role="dialog" aria-modal="true" aria-label="Edit picture"
      onPointerDown={(e) => e.stopPropagation()} onWheel={(e) => e.stopPropagation()} onContextMenu={(e) => e.preventDefault()}>
      <div className="ie-area" ref={areaRef}>
        {loadErr ? <div className="error">{loadErr}</div> : !pic ? <span className="faint">Opening the picture…</span> : (
          <div className="ie-pic" style={{ width: cw, height: ch }}>
            <canvas ref={canvasRef} style={{ width: cw, height: ch }} aria-label={`${item.name}, edited`} role="img" />
            <div className="ie-clip" aria-hidden="true"><div className="ie-shade" style={cropStyle} /></div>
            <div className="ie-crop" style={cropStyle} onPointerDown={startDrag('move')}>
              <span className="ie-third v1" /><span className="ie-third v2" /><span className="ie-third h1" /><span className="ie-third h2" />
              {HANDLES.map((h) => <span key={h} className={`ie-handle ${h}`} onPointerDown={startDrag(h)} />)}
            </div>
          </div>
        )}
        {busy && <div className="ie-busy" role="status">{busy}</div>}
      </div>
      <aside className="ie-panel">
        <div className="row-between">
          <h2 className="ie-title">Edit picture</h2>
          <button type="button" className="btn btn-icon btn-sm ghost" aria-label="Cancel (Esc)" title="Cancel (Esc)" disabled={!!busy} onClick={cancel}><CloseIcon size={12} /></button>
        </div>
        <p className="faint ie-note">Saved as a new picture next to the original, at full size. The original doesn't change.</p>

        {offer && kept && pic && (
          <div className="notice ie-kept">
            <span>Last time you closed this without saving.</span>
            <button type="button" className="btn btn-sm" onClick={() => { setEdit(() => kept.edit); setOffer(false); }} title="Your last changes to this picture (Ctrl+Z takes them away again)">Bring my changes back</button>
          </div>
        )}
        <section>
          <h3>Crop</h3>
          <div role="group" aria-label="Crop shape" className="seg ie-seg">
            {ASPECTS.map((a) => (
              <button key={a.id} type="button" className={edit.aspect === a.id ? 'on' : ''} onClick={() => setAspect(a.id)}>{a.label}</button>
            ))}
          </div>
          <span className="faint ie-small">Drag the corners or edges of the box; drag inside it to move it. {out.w} × {out.h}</span>
        </section>

        <section>
          <div className="row-between">
            <h3><label htmlFor="ie-angle">Straighten</label></h3>
            <span className="faint ie-val">{edit.angle > 0 ? '+' : ''}{edit.angle.toFixed(1)}°</span>
          </div>
          <input id="ie-angle" type="range" min={-MAX_ANGLE} max={MAX_ANGLE} step={0.1} value={edit.angle}
            onChange={(e) => setAngle(Number(e.target.value))} onDoubleClick={() => setAngle(0)} />
        </section>

        <section>
          <h3>Rotate and flip</h3>
          <div className="row ie-tools">
            <button type="button" className="btn btn-sm" title="Rotate left (Shift+R)" onClick={() => turn(-1)}><RotateIcon size={16} dir="left" /> Left</button>
            <button type="button" className="btn btn-sm" title="Rotate right (R)" onClick={() => turn(1)}><RotateIcon size={16} /> Right</button>
            <button type="button" className={`btn btn-sm${edit.flipH ? ' accent-soft' : ''}`} aria-pressed={edit.flipH} title="Flip left to right" onClick={() => setEdit((e) => ({ ...e, flipH: !e.flipH }))}><FlipIcon size={16} /> Flip</button>
            <button type="button" className={`btn btn-sm${edit.flipV ? ' accent-soft' : ''}`} aria-pressed={edit.flipV} title="Flip upside down" onClick={() => setEdit((e) => ({ ...e, flipV: !e.flipV }))}><FlipIcon size={16} dir="v" /> Flip</button>
          </div>
        </section>

        <section>
          <h3>Light and colour</h3>
          {SLIDERS.map((sl) => (
            <div key={sl.key} className="ie-slider">
              <label htmlFor={`ie-${sl.key}`}>{sl.label}</label>
              <input id={`ie-${sl.key}`} type="range" min={sl.min} max={100} step={1} value={edit.adjust[sl.key]}
                onChange={(e) => setAdjust(sl.key, Number(e.target.value))} onDoubleClick={() => setAdjust(sl.key, 0)} />
              <span className="faint ie-val">{edit.adjust[sl.key] > 0 && sl.min < 0 ? '+' : ''}{edit.adjust[sl.key]}</span>
            </div>
          ))}
          {hasAdjust(edit.adjust) && <button type="button" className="link ie-small" onClick={() => setEdit((e) => ({ ...e, adjust: NO_ADJUST }))}>Reset light and colour</button>}
        </section>

        <div className="ie-foot">
          {canSaveRotation && (
            <button type="button" className="btn btn-sm ie-wide" disabled={!!busy}
              title={losslessWay ? 'Keep the original turned this way, without changing its pixels (Ctrl+Z undoes it)' : 'Keep the original turned this way (Ctrl+Z undoes it)'}
              onClick={() => { unsaved.delete(item.key); props.onSaveRotation(edit.quarter); props.onClose(); }}>
              {losslessWay ? 'Save rotation to the original (lossless)' : 'Save rotation to the original'}
            </button>
          )}
          <div className="row" style={{ gap: 8 }}>
            <button type="button" className="btn btn-sm" disabled={!changed || !!busy} onClick={reset}>Reset</button>
            <button type="button" className="btn btn-sm" disabled={!steps.current.back.length || !!busy} onClick={() => step('back')} title="Undo the last change (Ctrl+Z; Ctrl+Y does it again)">Undo</button>
            <span style={{ flex: 1 }} />
            <button type="button" className="btn btn-sm" disabled={!!busy} onClick={cancel}>Cancel</button>
            <button type="button" className="btn btn-sm btn-primary" disabled={!changed || !pic || !!busy || item.itemId == null} onClick={saveCopy}
              title={changed ? 'Save the edited picture as a new picture next to the original' : 'Change something first'}>
              {busy ? 'Saving…' : 'Save as copy'}
            </button>
          </div>
        </div>
      </aside>
    </div>
  );
}
