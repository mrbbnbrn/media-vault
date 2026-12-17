// A picture decoded to fit into `max` pixels, with its real size, in a worker of
// its own (fitworker.ts), so it neither blocks the window nor the viewer's own
// decoding (picturecache.ts). In memory only.

export interface FitBitmap {
  /** The picture's real size (turned as the file says). */
  natural: { w: number; h: number };
  bmp: ImageBitmap;
}

export interface FitPixels {
  natural: { w: number; h: number };
  data: Uint8ClampedArray;
  w: number;
  h: number;
}

type Reply = { id: number; natural: { w: number; h: number }; bmp?: ImageBitmap; data?: ArrayBuffer; w?: number; h?: number; error?: string };

let worker: Worker | null | undefined;
let jobId = 0;
const jobs = new Map<number, { ok: (r: Reply) => void; fail: (e: Error) => void }>();

function fitter(): Worker | null {
  if (worker !== undefined) return worker;
  try {
    worker = new Worker(new URL('./fitworker.ts', import.meta.url), { type: 'module' });
    worker.onmessage = (e: MessageEvent<Reply>) => {
      const j = jobs.get(e.data.id);
      jobs.delete(e.data.id);
      if (!j) return e.data.bmp?.close();
      if (e.data.error != null) j.fail(new Error(e.data.error));
      else j.ok(e.data);
    };
    worker.onerror = () => {
      for (const j of jobs.values()) j.fail(new Error('worker failed'));
      jobs.clear();
      worker?.terminate();
      worker = null;
    };
  } catch {
    worker = null;
  }
  return worker;
}

async function ask(src: string, max: number, how: { flipY?: boolean; pixels?: boolean }): Promise<Reply | null> {
  const w = fitter();
  if (!w) return null;
  const r = await fetch(src);
  if (!r.ok) throw new Error(String(r.status));
  const bytes = await r.arrayBuffer();
  const id = ++jobId;
  return new Promise<Reply>((ok, fail) => {
    jobs.set(id, { ok, fail });
    w.postMessage({ id, bytes, max, ...how }, [bytes]);
  });
}

/** The picture as a bitmap no bigger than `max` (the caller closes it). Null when it can't be had this way. */
export async function bitmapToFit(src: string, max: number, flipY = false): Promise<FitBitmap | null> {
  try {
    const r = await ask(src, max, { flipY });
    return r?.bmp ? { natural: r.natural, bmp: r.bmp } : null;
  } catch {
    return null;
  }
}

/** The picture's pixels no bigger than `max`. Null when it can't be read. */
export async function pixelsToFit(src: string, max: number): Promise<FitPixels | null> {
  try {
    const r = await ask(src, max, { pixels: true });
    return r?.data ? { natural: r.natural, data: new Uint8ClampedArray(r.data), w: r.w!, h: r.h! } : null;
  } catch {
    return null;
  }
}
