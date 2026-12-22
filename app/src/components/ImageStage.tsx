// Pictures and GIFs are drawn by the app itself onto a canvas, so the
// scaling is under our control (like IrfanView):
//  - shrinking to fit: high-quality resampling, or hard pixels
//  - zoomed in past 100%: smooth, or crisp square pixels (pixel art)
//  - optional light sharpening after smoothing
// GIFs / animated WebP are decoded frame by frame (WebCodecs ImageDecoder),
// which also gives pause, single-frame steps and A–B loops. Engines without
// ImageDecoder fall back to a plain <img>.
//
// Big photos are decoded off the main thread at about the size they are shown
// at, again when the box grows (full screen, a panel on its own), and the whole
// picture only once you zoom in past that (picturecache.ts, which also keeps
// the last few decoded and the next ones decoded ahead of time).
//
// Everything stays in memory; nothing is written to disk.

import { errText } from '../text';
import { NO_MEMORY } from '../wholepicture';
import { useEffect, useImperativeHandle, useRef, useState, type Ref } from 'react';
import { animationMs } from '../media';
import { bigEnough, cachedPicture, fullPicture, holdPicture, loadPicture, resizedPicture, resizeOffThread, type Picture, type ShownBox } from '../picturecache';
import type { ViewerSettings } from '../api';
import { turnedSize, turnedStyle, turnMatrix, type Quarter } from '../rotation';
import { cssFit, fitScale, type Fit } from '../flip';

export interface Zoom {
  s: number;
  x: number;
  y: number;
}

export interface ImageInfo {
  width: number;
  height: number;
  /** Animated: number of frames and one loop's length. */
  frames: number;
  loopMs: number;
}

export interface ImageStageHandle {
  /** GIFs: pause or play. */
  setPaused: (p: boolean) => void;
  /** GIFs: one frame forward (+1) or back (−1); pauses. */
  step: (dir: 1 | -1) => void;
  /** GIFs: loop between two frames (inclusive), or null for the whole GIF. */
  setLoop: (loop: { a: number; b: number } | null) => void;
  frame: () => number;
  /** GIFs: show this frame (pauses). */
  seek: (index: number) => void;
  /** The picture as shown (current GIF frame), at full size. */
  capture: () => Promise<Blob | null>;
}

interface Props {
  src: string;
  kind: 'image' | 'gif';
  name: string;
  fit: Fit;
  zoom: Zoom;
  /** Shown turned this many clockwise quarter turns (rotation.ts). */
  rot?: Quarter;
  /** The picture's size if known (lets a big photo be decoded at screen size). */
  size?: { w: number; h: number } | null;
  prefs: ViewerSettings;
  paused: boolean;
  className?: string;
  onInfo?: (i: ImageInfo) => void;
  onFrame?: (index: number, count: number) => void;
  /** GIFs: each shown frame itself, at once (3D for moving pictures draws it too). Only valid during the call. */
  onFrameImage?: (image: VideoFrameLike, index: number) => void;
  onError?: (why?: string) => void;
  ref?: Ref<ImageStageHandle>;
}

type DecoderLike = {
  tracks: { ready: Promise<void>; selectedTrack: { frameCount: number } | null };
  completed: Promise<void>;
  decode: (o: { frameIndex: number }) => Promise<{ image: VideoFrameLike }>;
  close: () => void;
};
export type VideoFrameLike = CanvasImageSource & { duration: number | null; displayWidth: number; displayHeight: number; close: () => void };

const hasDecoder = typeof window !== 'undefined' && 'ImageDecoder' in window;

function mimeOf(name: string, bytes: Uint8Array): string {
  if (bytes[0] === 0x47 && bytes[1] === 0x49) return 'image/gif';
  if (name.toLowerCase().endsWith('.webp')) return 'image/webp';
  return 'image/gif';
}

export function ImageStage(props: Props) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const boxRef = useRef<HTMLDivElement>(null);
  const [fallback, setFallback] = useState<string | null>(null);
  const [size, setSize] = useState({ w: 1, h: 1 });

  // What is drawn: a still bitmap, or the current GIF frame.
  const still = useRef<ImageBitmap | null>(null);
  /** The decoded picture `still` comes from (the picture cache's: never closed here). */
  const picture = useRef<Picture | null>(null);
  /** The whole picture, decoded once zoomed in past that copy. */
  const full = useRef<ImageBitmap | null>(null);
  const fullAsked = useRef<Promise<void> | null>(null);
  /** It couldn't be decoded (no memory just then): not asked again before this time. */
  const fullAgainAt = useRef(0);
  const growTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const stillSrc = () => full.current ?? still.current;
  const frame = useRef<VideoFrameLike | null>(null);
  const hq = useRef<{ w: number; h: number; bmp: ImageBitmap } | null>(null);
  const natural = useRef({ w: 0, h: 0 });
  const decoder = useRef<DecoderLike | null>(null);
  const anim = useRef({ index: 0, count: 1, paused: false, loop: null as { a: number; b: number } | null, timer: 0 as unknown as ReturnType<typeof setTimeout>, gen: 0 });
  const propsRef = useRef(props);
  propsRef.current = props;

  // ---- drawing --------------------------------------------------------------------------

  const draw = () => {
    const c = canvasRef.current;
    const src: CanvasImageSource | null = frame.current ?? stillSrc();
    const { w: nw, h: nh } = natural.current;
    if (!c || !src || !nw || !nh) return;
    // A picture let go of meanwhile (width 0) can't be drawn; what the canvas shows stays.
    if (typeof ImageBitmap !== 'undefined' && src instanceof ImageBitmap && src.width === 0) return;
    const p = propsRef.current;
    const dpr = window.devicePixelRatio || 1;
    const W = c.clientWidth;
    const H = c.clientHeight;
    const cw = Math.max(1, Math.round(W * dpr));
    const ch = Math.max(1, Math.round(H * dpr));
    if (c.width !== cw || c.height !== ch) {
      c.width = cw;
      c.height = ch;
    }
    const ctx = c.getContext('2d');
    if (!ctx) return;
    // Turned: the fit uses the turned shape; the picture is drawn turned into that box.
    const r = p.rot ?? 0;
    const t = turnedSize({ w: nw, h: nh }, r);
    const k = fitScale(W, H, t.w, t.h, p.fit);
    const dw = t.w * k;
    const dh = t.h * k;
    const z = p.zoom;
    let x = (z.x + z.s * (W - dw) / 2) * dpr;
    let y = (z.y + z.s * (H - dh) / 2) * dpr;
    let w = z.s * dw * dpr;
    let h = z.s * dh * dpr;
    // At 100 % each of its pixels falls on exactly one of the screen's (half a pixel off, all of them would blur).
    if (Math.abs(w - t.w) < 0.5) {
      x = Math.round(x);
      y = Math.round(y);
      w = t.w;
      h = t.h;
    }
    // The picture's own (unturned) drawn size.
    const iw = r % 2 ? h : w;
    const ih = r % 2 ? w : h;
    const shrinking = iw < nw - 0.5;
    // More pixels than this copy holds: a bigger copy when the box grew, the whole picture when zoomed in.
    const pic = picture.current;
    if (pic && !pic.full && !full.current && still.current && iw > still.current.width * 1.05) {
      if (z.s <= 1.001) growSoon();
      else if (!fullAsked.current && performance.now() >= fullAgainAt.current) void loadFull();
    }
    const smooth = shrinking ? p.prefs.smoothFit : p.prefs.smoothZoom;
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, cw, ch);
    ctx.imageSmoothingEnabled = smooth;
    ctx.imageSmoothingQuality = 'high';
    const pre = hq.current;
    const preFits = !!pre && Math.abs(pre.w - iw) < 1.5 && Math.abs(pre.h - ih) < 1.5;
    // Between screen size and full size, until the sharp resample (made in the worker) is there:
    // the smaller copy, a little soft, rather than shrinking the whole big picture here.
    const img: CanvasImageSource = !frame.current && full.current && still.current?.width && shrinking && smooth && !preFits && iw <= 8192 && ih <= 8192 ? still.current : src;
    try {
      if (shrinking && smooth && pre && preFits && !frame.current) {
        // Whole pixels, so the resampled picture stays sharp.
        const bw = r % 2 ? pre.h : pre.w;
        const bh = r % 2 ? pre.w : pre.h;
        ctx.setTransform(...turnMatrix(r, Math.round(x), Math.round(y), bw, bh));
        ctx.drawImage(pre.bmp, 0, 0);
      } else if (r === 0 && typeof ImageBitmap !== 'undefined' && img instanceof ImageBitmap && (x < 0 || y < 0 || x + w > cw || y + h > ch)) {
        // Zoomed in: draw only the part of the picture that is on screen (a 50 MP picture is mostly off screen).
        const kx = img.width / w;
        const ky = img.height / h;
        const sx0 = Math.max(0, Math.floor(Math.max(0, -x) * kx) - 1);
        const sy0 = Math.max(0, Math.floor(Math.max(0, -y) * ky) - 1);
        const sx1 = Math.min(img.width, Math.ceil(Math.min(w, cw - x) * kx) + 1);
        const sy1 = Math.min(img.height, Math.ceil(Math.min(h, ch - y) * ky) + 1);
        if (sx1 > sx0 && sy1 > sy0) ctx.drawImage(img, sx0, sy0, sx1 - sx0, sy1 - sy0, x + sx0 / kx, y + sy0 / ky, (sx1 - sx0) / kx, (sy1 - sy0) / ky);
      } else {
        ctx.setTransform(...turnMatrix(r, x, y, w, h));
        ctx.drawImage(img, 0, 0, iw, ih);
      }
    } catch {
      // (A picture let go of between the check and here: drawn again with the next one.)
      return;
    }
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    c.style.filter = p.prefs.sharpen && smooth ? 'url(#mv-sharpen)' : '';
    // Shown only once it holds a picture: a new, still-empty canvas can flash white for a frame on some graphics cards.
    if (c.style.visibility) c.style.visibility = '';
    // A high-quality resample for this size is made once the zoom settles.
    // (Only from a source with at least that many pixels: blowing up the smaller copy gains nothing.)
    const base = stillSrc();
    if (shrinking && smooth && !frame.current && base && base.width >= iw - 1 && !preFits) scheduleHq(iw, ih);
  };

  const hqTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const scheduleHq = (w: number, h: number) => {
    if (hqTimer.current) clearTimeout(hqTimer.current);
    hqTimer.current = setTimeout(async () => {
      const bmp = stillSrc();
      if (!bmp || w < 1 || h < 1 || w > 8192 || h > 8192) return;
      try {
        // In the worker either way (here it would stop the window for a moment); from the file when
        // the whole picture is there (copying all its pixels over would take longer).
        const pic = picture.current;
        const r = pic && bmp === full.current ? await resizedPicture(pic, w, h) : await resizeOffThread(bmp, w, h);
        if (!r) return;
        if (stillSrc() !== bmp) return r.close();
        hq.current?.bmp.close();
        hq.current = { w: Math.round(w), h: Math.round(h), bmp: r };
        draw();
      } catch {
        /* the plain draw stays */
      }
    }, 140);
  };

  /** The box it is shown in now, for the picture cache. */
  const shownBox = (): ShownBox | undefined => {
    const el = boxRef.current;
    if (!el?.clientWidth || !el.clientHeight) return undefined;
    const dpr = window.devicePixelRatio || 1;
    return { w: Math.round(el.clientWidth * dpr), h: Math.round(el.clientHeight * dpr), fit: propsRef.current.fit, turned: (propsRef.current.rot ?? 0) % 2 === 1 };
  };
  /** The box grew past this copy: one for the new box, once the size has settled. */
  const growSoon = () => {
    if (growTimer.current) clearTimeout(growTimer.current);
    growTimer.current = setTimeout(() => {
      growTimer.current = null;
      const pic = picture.current;
      const box = shownBox();
      if (!pic || !box || bigEnough(pic, box)) return;
      loadPicture(pic.src, 'image', pic.natural, box).then(
        (got) => !('gif' in got) && picture.current === pic && got !== pic && use(got),
        () => {
          /* this copy stays, a little soft */
        },
      );
    }, 120);
  };
  /** Draw this decoded picture from now on. */
  const use = (pic: Picture) => {
    picture.current = pic;
    still.current = pic.bmp;
    natural.current = pic.natural;
    draw();
  };

  /** Decode the whole picture once (it is drawn from then on); resolves when it is there or failed. */
  const loadFull = (): Promise<void> => {
    const pic = picture.current;
    if (!pic) return Promise.resolve();
    if (fullAsked.current) return fullAsked.current;
    fullAsked.current = fullPicture(pic)
      .then((bmp) => {
        if (!bmp) return;
        if (picture.current?.src !== pic.src || full.current) return bmp.close();
        full.current = bmp;
        // A resample made from the smaller copy is redone from the whole picture.
        hq.current?.bmp.close();
        hq.current = null;
        draw();
      })
      .catch(() => {
        // The smaller copy stays; asked again a little later, if it is still needed then.
        if (picture.current?.src !== pic.src) return;
        fullAsked.current = null;
        fullAgainAt.current = performance.now() + 2000;
      });
    return fullAsked.current;
  };

  // When what the picture looks like changes (zoom, fit, turn, scaling settings, the box's size);
  // not on every render of the viewer (a slideshow, the video clock or the beat meter
  // re-render it several times a second). New pictures and resamples draw themselves.
  useEffect(draw, [props.zoom, props.fit, props.rot, props.prefs, size, props.src]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    const el = boxRef.current;
    if (!el) return;
    const ro = new ResizeObserver(() => {
      setSize({ w: el.clientWidth, h: el.clientHeight });
      requestAnimationFrame(() => draw()); // again once layout has settled
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  void size;

  // ---- loading --------------------------------------------------------------------------

  useEffect(() => {
    let cancelled = false;
    const st = anim.current;
    st.gen += 1;
    const gen = st.gen;
    const unhold = holdPicture(props.src);
    (async () => {
      // A smaller copy that is there already (another window's) shows until the right one is decoded.
      const have = props.kind === 'image' ? cachedPicture(props.src) : undefined;
      const info = (p: Picture) => props.onInfo?.({ width: p.natural.w, height: p.natural.h, frames: 0, loopMs: 0 });
      if (have && !('gif' in have)) {
        use(have);
        // (After this round of effects: the player forgets the last picture's size in one of them.)
        await null;
        if (cancelled) return;
        info(have);
      }
      const got = await loadPicture(props.src, props.kind, props.kind === 'image' ? props.size : null, shownBox());
      if (cancelled || got === have) return;
      if ('gif' in got) {
        const bytes = got.bytes;
        const loopMs = animationMs(bytes);
        const Dec = (window as unknown as { ImageDecoder?: new (o: { data: Uint8Array; type: string }) => DecoderLike }).ImageDecoder;
        if (!hasDecoder || !Dec) {
          const url = URL.createObjectURL(new Blob([bytes], { type: mimeOf(props.name, bytes) }));
          setFallback(url);
          const img = new Image();
          img.onload = () => props.onInfo?.({ width: img.naturalWidth, height: img.naturalHeight, frames: 0, loopMs });
          img.onerror = () => !cancelled && props.onError?.();
          img.src = url;
          return;
        }
        const dec = new Dec({ data: bytes, type: mimeOf(props.name, bytes) });
        decoder.current = dec;
        await dec.tracks.ready;
        await dec.completed.catch(() => {});
        if (cancelled || gen !== st.gen) return dec.close();
        st.count = Math.max(1, dec.tracks.selectedTrack?.frameCount ?? 1);
        st.index = 0;
        st.loop = null;
        const first = await dec.decode({ frameIndex: 0 });
        if (cancelled || gen !== st.gen) {
          first.image.close();
          return dec.close();
        }
        frame.current = first.image;
        natural.current = { w: first.image.displayWidth, h: first.image.displayHeight };
        props.onInfo?.({ width: natural.current.w, height: natural.current.h, frames: st.count, loopMs });
        props.onFrame?.(0, st.count);
        props.onFrameImage?.(first.image, 0);
        draw();
        schedule(first.image.duration);
      } else {
        use(got);
        if (!have) info(got);
      }
    })().catch((e) => !cancelled && !picture.current && props.onError?.(errText(e) === NO_MEMORY ? NO_MEMORY : undefined));
    return () => {
      cancelled = true;
      st.gen += 1;
      clearTimeout(st.timer);
      if (hqTimer.current) clearTimeout(hqTimer.current);
      if (growTimer.current) clearTimeout(growTimer.current);
      frame.current?.close();
      frame.current = null;
      still.current = null;
      picture.current = null;
      unhold();
      full.current?.close();
      full.current = null;
      fullAsked.current = null;
      fullAgainAt.current = 0;
      hq.current?.bmp.close();
      hq.current = null;
      decoder.current?.close();
      decoder.current = null;
      setFallback((u) => {
        if (u) URL.revokeObjectURL(u);
        return null;
      });
    };
  }, [props.src]); // eslint-disable-line react-hooks/exhaustive-deps

  // ---- GIF playback -----------------------------------------------------------------------

  const show = async (i: number) => {
    const dec = decoder.current;
    const st = anim.current;
    if (!dec) return null;
    const gen = st.gen;
    const r = await dec.decode({ frameIndex: i }).catch(() => null);
    if (!r || gen !== st.gen) {
      r?.image.close();
      return null;
    }
    frame.current?.close();
    frame.current = r.image;
    st.index = i;
    propsRef.current.onFrame?.(i, st.count);
    propsRef.current.onFrameImage?.(r.image, i);
    draw();
    return r.image;
  };

  const nextIndex = (i: number) => {
    const st = anim.current;
    const lo = st.loop ? Math.min(st.loop.a, st.loop.b) : 0;
    const hi = st.loop ? Math.max(st.loop.a, st.loop.b) : st.count - 1;
    return i >= hi || i < lo ? lo : i + 1;
  };

  function schedule(durUs: number | null) {
    const st = anim.current;
    clearTimeout(st.timer);
    if (st.paused || st.count < 2) return;
    const ms = durUs && durUs > 0 ? Math.max(20, durUs / 1000) : 100;
    const gen = st.gen;
    st.timer = setTimeout(async () => {
      if (gen !== st.gen || st.paused) return;
      const img = await show(nextIndex(st.index));
      if (img && gen === st.gen) schedule(img.duration);
    }, ms);
  }

  useEffect(() => {
    const st = anim.current;
    st.paused = props.paused;
    if (props.paused) clearTimeout(st.timer);
    else if (frame.current) schedule(frame.current.duration);
  }, [props.paused]); // eslint-disable-line react-hooks/exhaustive-deps

  useImperativeHandle(props.ref, () => ({
    setPaused: (p) => {
      anim.current.paused = p;
      if (p) clearTimeout(anim.current.timer);
      else if (frame.current) schedule(frame.current.duration);
    },
    step: (dir) => {
      const st = anim.current;
      st.paused = true;
      clearTimeout(st.timer);
      if (!decoder.current) return;
      show((st.index + dir + st.count) % st.count);
    },
    setLoop: (loop) => {
      anim.current.loop = loop;
    },
    frame: () => anim.current.index,
    seek: (i) => {
      const st = anim.current;
      st.paused = true;
      clearTimeout(st.timer);
      if (decoder.current) show(Math.max(0, Math.min(st.count - 1, Math.round(i))));
    },
    capture: async () => {
      // At full size: decode the whole picture first if only the screen-sized copy is there.
      if (!frame.current && !full.current && picture.current && !picture.current.full) await loadFull();
      if (!frame.current && !full.current && picture.current && !picture.current.full) return null; // (never a small copy blown up)
      const src: CanvasImageSource | null = frame.current ?? stillSrc();
      const { w, h } = natural.current;
      if (!src || !w || !h) return null;
      // Turned as it is shown.
      const r = propsRef.current.rot ?? 0;
      const t = turnedSize({ w, h }, r);
      const c = document.createElement('canvas');
      c.width = t.w;
      c.height = t.h;
      const ctx = c.getContext('2d')!;
      ctx.setTransform(...turnMatrix(r, 0, 0, t.w, t.h));
      ctx.drawImage(src, 0, 0, w, h);
      return new Promise((res) => c.toBlob((b) => res(b), 'image/png'));
    },
  }));

  if (fallback) {
    // No frame decoder in this engine: a plain image, zoomed by CSS.
    const z = props.zoom;
    return (
      <div ref={boxRef} className="image-stage">
        <div className="zoom-layer" style={{ transform: `translate(${z.x}px, ${z.y}px) scale(${z.s})` }}>
          <img className={`media ${props.className ?? ''}`}
            style={{ objectFit: cssFit(props.fit), imageRendering: props.prefs.smoothZoom ? undefined : 'pixelated', ...turnedStyle(props.rot ?? 0, size.w, size.h) }}
            src={fallback} alt={props.name} draggable={false} />
        </div>
      </div>
    );
  }
  return (
    <div ref={boxRef} className="image-stage">
      <canvas ref={canvasRef} className={`media-canvas ${props.className ?? ''}`} role="img" aria-label={props.name} style={{ visibility: 'hidden' }} />
    </div>
  );
}
