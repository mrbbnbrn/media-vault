// Making the grid's previews in the window, in memory (nothing decrypted
// ever reaches the disk), when the video tool can't:
//  - the frame strip (48 small frames in one WebP picture: flip-books and
//    seek-bar previews), and
//  - the preview clip (a few seconds of small silent video that grid tiles
//    play), encoded with WebCodecs and written as WebM (webm.ts);
//  - for a GIF only a clip: its whole loop, frame by frame.
//
// The video is seeked once per piece and then played (muted, at double speed)
// while frames are picked up as they are shown — far quicker than seeking to
// each of the 48 strip frames, which made the decoder start again from the
// keyframe before every single one.

import { COLS, ROWS, FRAMES, frameTimes, tinyPieces, tinySize } from './previews';
import { mediaError } from './retries';
import { writeWebm, type WebmFrame } from './webm';
import { canvasPicture, STRIP_JPEG_QUALITY, STRIP_WEBP_QUALITY } from './canvaspic';

const CELL = 240;
/** At most this many frames a second, and about this many bits (as videotool.rs). */
export const TINY_FPS = 30;
const TINY_BITRATE = 1_500_000;
/** How fast the pieces are played while their frames are picked up. */
const PLAY_RATE = 2;

const timeout = <T,>(p: Promise<T>, ms: number, what = 'timeout') =>
  Promise.race([p, new Promise<T>((_, rej) => setTimeout(() => rej(new Error(what)), ms))]);

export interface Made {
  strip?: Uint8Array;
  /** null = this window can't encode video (no WebCodecs encoder for VP9/VP8). */
  tiny?: Uint8Array | null;
  /** How long it took (ms), for the measurements in the notes. */
  ms: number;
}

let codecChoice: Promise<{ codec: string; webm: 'V_VP9' | 'V_VP8' } | null> | null = null;

/** The video encoder this window has: VP9, else VP8 (both play everywhere in Chromium). */
export function tinyEncoder(): Promise<{ codec: string; webm: 'V_VP9' | 'V_VP8' } | null> {
  if (!codecChoice) {
    codecChoice = (async () => {
      if (typeof VideoEncoder === 'undefined') return null;
      for (const [codec, webm] of [['vp09.00.31.08', 'V_VP9'], ['vp8', 'V_VP8']] as const) {
        try {
          const s = await VideoEncoder.isConfigSupported({ codec, width: 960, height: 540, bitrate: TINY_BITRATE, framerate: TINY_FPS });
          if (s.supported) return { codec, webm };
        } catch {
          // try the next one
        }
      }
      return null;
    })();
  }
  return codecChoice;
}

function seek(v: HTMLVideoElement, t: number): Promise<void> {
  return timeout(
    new Promise<void>((res, rej) => {
      v.onseeked = () => res();
      v.onerror = () => rej(new Error('unreadable'));
      v.currentTime = t;
    }),
    15_000,
  );
}

/** Wait until the window is shown again (pictures aren't drawn while it is hidden). */
function whenVisible(): Promise<void> {
  if (typeof document === 'undefined' || document.visibilityState === 'visible') return Promise.resolve();
  return new Promise((res) => {
    const on = () => {
      if (document.visibilityState === 'visible') {
        document.removeEventListener('visibilitychange', on);
        res();
      }
    };
    document.addEventListener('visibilitychange', on);
  });
}

/**
 * Plays `v` from where it is until `end` (seconds), calling `frame` with the
 * time of each frame as it is shown. Resolves at `end`, at the video's end,
 * or after a generous timeout.
 */
function playThrough(v: HTMLVideoElement, end: number, frame: (t: number) => void): Promise<void> {
  return new Promise<void>((res) => {
    let done = false;
    const finish = () => {
      if (done) return;
      done = true;
      clearTimeout(guard);
      v.pause();
      res();
    };
    const guard = setTimeout(finish, ((end - v.currentTime) / PLAY_RATE) * 1000 * 3 + 4000);
    v.onended = finish;
    if (typeof v.requestVideoFrameCallback === 'function') {
      const cb = (_now: number, m: VideoFrameCallbackMetadata) => {
        if (done) return;
        frame(m.mediaTime);
        if (m.mediaTime >= end - 0.001) finish();
        else v.requestVideoFrameCallback(cb);
      };
      v.requestVideoFrameCallback(cb);
    } else {
      const tick = () => {
        if (done) return;
        frame(v.currentTime);
        if (v.currentTime >= end - 0.001) finish();
        else setTimeout(tick, 1000 / (TINY_FPS * PLAY_RATE * 2));
      };
      setTimeout(tick, 0);
    }
    v.playbackRate = PLAY_RATE;
    v.play().catch(finish);
  });
}

/** Make what `want` asks for from one video. Throws when the video can't be read. */
export async function makeVideoPreviews(src: string, want: { strip: boolean; tiny: boolean }): Promise<Made> {
  const started = performance.now();
  const enc = want.tiny ? await tinyEncoder() : null;
  const v = document.createElement('video');
  v.crossOrigin = 'anonymous';
  v.muted = true;
  v.preload = 'auto';
  v.playsInline = true;
  let encoder: VideoEncoder | null = null;
  try {
    v.src = src;
    await timeout(
      new Promise<void>((res, rej) => {
        v.onloadeddata = () => res();
        v.onerror = () => rej(mediaError(v));
      }),
      30_000,
    );
    if (!v.videoWidth) throw new Error('no picture');
    const dur = Number.isFinite(v.duration) && v.duration > 0 ? v.duration : 0;

    // The strip.
    const a = v.videoWidth / v.videoHeight;
    const cw = Math.round(a >= 1 ? CELL : CELL * a);
    const ch = Math.round(a >= 1 ? CELL / a : CELL);
    const strip = want.strip ? document.createElement('canvas') : null;
    const sg = strip?.getContext('2d') ?? null;
    if (strip && sg) {
      strip.width = cw * COLS;
      strip.height = ch * ROWS;
      sg.imageSmoothingQuality = 'high';
    }
    const stripTimes = want.strip ? frameTimes(dur) : [];
    const filled = new Array<boolean>(FRAMES).fill(false);
    const cell = (i: number) => {
      sg!.drawImage(v, (i % COLS) * cw, Math.floor(i / COLS) * ch, cw, ch);
      filled[i] = true;
    };

    // The tiny clip.
    const plan = tinyPieces(dur);
    const size = tinySize(v.videoWidth, v.videoHeight);
    const chunks: WebmFrame[] = [];
    let encodeError: unknown = null;
    let small: HTMLCanvasElement | null = null;
    let sx: CanvasRenderingContext2D | null = null;
    if (enc) {
      encoder = new VideoEncoder({
        output: (chunk) => {
          const data = new Uint8Array(chunk.byteLength);
          chunk.copyTo(data);
          chunks.push({ data, timestampUs: chunk.timestamp, key: chunk.type === 'key' });
        },
        error: (e) => {
          encodeError = e;
        },
      });
      encoder.configure({ codec: enc.codec, width: size.w, height: size.h, bitrate: TINY_BITRATE, framerate: TINY_FPS, latencyMode: 'quality' });
      small = document.createElement('canvas');
      small.width = size.w;
      small.height = size.h;
      sx = small.getContext('2d', { alpha: false });
      if (sx) sx.imageSmoothingQuality = 'high';
    }

    // Pieces to play: the tiny clip's pieces, stretched to cover the strip's frames.
    const runs = plan.starts.map((s) => ({ start: s, tinyEnd: s + plan.piece, end: s + plan.piece }));
    if (want.strip) {
      for (let i = 0; i < FRAMES; i++) {
        const t = stripTimes[i];
        const r = runs.find((x) => t >= x.start - 0.001 && t <= x.end + 2) ?? runs[runs.length - 1];
        if (t > r.end) r.end = Math.min(dur, t + 0.05);
      }
    }
    if (!enc) for (const r of runs) r.tinyEnd = r.start;

    let base = 0;
    const step = 1 / TINY_FPS;
    for (const run of runs) {
      await whenVisible();
      await seek(v, Math.min(run.start, Math.max(0, dur - 0.05)));
      let nextTiny = run.start;
      let first = true;
      const take = (t: number) => {
        if (strip) {
          for (let i = 0; i < FRAMES; i++) if (!filled[i] && stripTimes[i] <= t + 0.02 && stripTimes[i] >= run.start - 0.001) cell(i);
        }
        if (encoder && sx && small && t < run.tinyEnd && t >= nextTiny - step / 2 && encoder.state === 'configured') {
          // Too much waiting to be encoded: skip a frame rather than pile up.
          if (encoder.encodeQueueSize > 12) return;
          sx.drawImage(v, 0, 0, size.w, size.h);
          const ts = Math.round((base + Math.max(0, t - run.start)) * 1e6);
          const f = new VideoFrame(small, { timestamp: ts, duration: Math.round(step * 1e6) });
          encoder.encode(f, { keyFrame: first });
          f.close();
          first = false;
          while (nextTiny <= t + step / 2) nextTiny += step;
        }
      };
      take(v.currentTime);
      if (run.end > v.currentTime + 0.01) await playThrough(v, run.end, take);
      base += Math.max(step, run.tinyEnd - run.start);
    }

    // Any strip frames the playing skipped: one seek each.
    if (strip) {
      for (let i = 0; i < FRAMES; i++) {
        if (filled[i]) continue;
        await seek(v, stripTimes[i]);
        cell(i);
      }
    }

    const out: Made = { ms: 0 };
    if (strip) {
      // WebP (smaller); older strips are JPEG and keep working (the vault tells them apart).
      const blob = await canvasPicture(strip, STRIP_WEBP_QUALITY, STRIP_JPEG_QUALITY);
      out.strip = new Uint8Array(await blob.arrayBuffer());
    }
    if (want.tiny) {
      if (encoder && enc) {
        await encoder.flush();
        if (encodeError) throw encodeError instanceof Error ? encodeError : new Error('could not encode');
        out.tiny = chunks.length ? writeWebm({ codec: enc.webm, width: size.w, height: size.h }, chunks, Math.round(base * 1e6)) : null;
      } else {
        out.tiny = null;
      }
    }
    out.ms = Math.round(performance.now() - started);
    return out;
  } finally {
    if (encoder && encoder.state !== 'closed') encoder.close();
    v.removeAttribute('src');
    v.load();
  }
}

// ---- GIFs ------------------------------------------------------------------------------------------

/** A clip shows at most this much of a GIF, and short ones go round until it is this long (ms; as videotool.rs). */
const GIF_MOST_MS = 15_000;
const GIF_LEAST_MS = 4_000;
/** What shows through a GIF's see-through parts: the colour of a tile. */
const TILE_COLOUR = '#1a1d22';

/**
 * When each frame of a GIF's clip is shown: `delays` are the GIF's own (ms). The whole loop at its own
 * pace, at most about 30 frames a second, round and round until the clip is long enough. Empty: it doesn't move.
 */
export function gifFrames(delays: number[]): { frames: { index: number; ms: number }[]; total: number } {
  if (delays.length < 2) return { frames: [], total: 0 };
  const once: { index: number; ms: number }[] = [];
  let at = 0;
  for (let i = 0; i < delays.length && at < GIF_MOST_MS; i++) {
    if (!once.length || at - once[once.length - 1].ms >= 29) once.push({ index: i, ms: at });
    at += delays[i];
  }
  const loop = Math.min(at, GIF_MOST_MS);
  const rounds = Math.max(1, Math.ceil(GIF_LEAST_MS / loop));
  return { frames: Array.from({ length: rounds }, (_, r) => once.map((f) => ({ index: f.index, ms: f.ms + r * loop }))).flat(), total: rounds * loop };
}

interface AnimationDecoder {
  tracks: { ready: Promise<void>; selectedTrack: { frameCount: number } | null };
  completed: Promise<void>;
  decode(o: { frameIndex: number }): Promise<{ image: VideoFrame }>;
  close(): void;
}

/** The clip of a GIF or animated WebP. `tiny` null: it doesn't move, or this window can't encode video. */
export async function makeGifClip(src: string): Promise<{ tiny: Uint8Array | null }> {
  const enc = await tinyEncoder();
  const Decoder = (globalThis as unknown as { ImageDecoder?: new (o: { data: ArrayBuffer; type: string }) => AnimationDecoder }).ImageDecoder;
  if (!enc || !Decoder) return { tiny: null };
  const r = await timeout(fetch(src), 30_000);
  if (!r.ok) throw new Error('network');
  const d = new Decoder({ data: await r.arrayBuffer(), type: r.headers.get('content-type') || 'image/gif' });
  let encoder: VideoEncoder | null = null;
  try {
    await timeout(d.completed, 30_000);
    const delays: number[] = [];
    const count = d.tracks.selectedTrack?.frameCount ?? 0;
    for (let i = 0, sum = 0; i < count && sum < GIF_MOST_MS; i++) {
      const { image } = await d.decode({ frameIndex: i });
      const ms = Math.max(1, (image.duration ?? 100_000) / 1000);
      image.close();
      delays.push(ms);
      sum += ms;
    }
    const plan = gifFrames(delays);
    if (!plan.frames.length) return { tiny: null };
    const chunks: WebmFrame[] = [];
    let failed: unknown = null;
    encoder = new VideoEncoder({
      output: (chunk) => {
        const data = new Uint8Array(chunk.byteLength);
        chunk.copyTo(data);
        chunks.push({ data, timestampUs: chunk.timestamp, key: chunk.type === 'key' });
      },
      error: (e) => {
        failed = e;
      },
    });
    let size = { w: 0, h: 0 };
    const canvas = document.createElement('canvas');
    let g: CanvasRenderingContext2D | null = null;
    for (const f of plan.frames) {
      const { image } = await d.decode({ frameIndex: f.index });
      if (!g) {
        size = tinySize(image.displayWidth, image.displayHeight);
        canvas.width = size.w;
        canvas.height = size.h;
        g = canvas.getContext('2d', { alpha: false })!;
        g.imageSmoothingQuality = 'high';
        encoder.configure({ codec: enc.codec, width: size.w, height: size.h, bitrate: TINY_BITRATE, framerate: TINY_FPS, latencyMode: 'quality' });
      }
      g.fillStyle = TILE_COLOUR;
      g.fillRect(0, 0, size.w, size.h);
      g.drawImage(image, 0, 0, size.w, size.h);
      image.close();
      while (encoder.encodeQueueSize > 4 && !failed) await new Promise((res) => setTimeout(res, 10));
      if (failed) break;
      const v = new VideoFrame(canvas, { timestamp: Math.round(f.ms * 1000) });
      encoder.encode(v, { keyFrame: f.ms === 0 });
      v.close();
    }
    if (!failed) await encoder.flush();
    if (failed) throw failed instanceof Error ? failed : new Error('could not encode');
    return { tiny: chunks.length ? writeWebm({ codec: enc.webm, width: size.w, height: size.h }, chunks, Math.round(plan.total * 1000)) : null };
  } finally {
    if (encoder && encoder.state !== 'closed') encoder.close();
    d.close();
  }
}
