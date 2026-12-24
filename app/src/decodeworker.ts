// Decodes pictures for the viewer away from the window's main thread
// (picturecache.ts). Even createImageBitmap, which decodes in the
// background, does its high-quality resize on the thread that called it, so
// shrinking a 50-megapixel photo to screen size there would freeze the
// window for a moment. Here it doesn't matter.
//
// In: { id, bytes: ArrayBuffer (transferred), resizeWidth?, resizeHeight?, pixels? }
// Out: { id, bmp, bytes } (both transferred back) or { id, error, bytes };
// with `pixels`: { id, data: ArrayBuffer (RGBA), w, h, bytes } instead of the bitmap
// (the 3D models' input and the 3D layers: no picture work on the window's thread at all).
// Or In: { id, bmp, resizeWidth, resizeHeight, pixels? }: a copy of a decoded picture, sharply resized.
// Out: { id, bmp }, or with `pixels` { id, data, w, h }.

interface Job {
  id: number;
  bytes: ArrayBuffer;
  bmp?: ImageBitmap;
  resizeWidth?: number;
  resizeHeight?: number;
  pixels?: boolean;
}

const post = (msg: unknown, transfer: Transferable[]) => (self as unknown as Worker).postMessage(msg, transfer);

/** The bitmap's RGBA pixels (it is closed). */
function read(bmp: ImageBitmap): { data: ArrayBuffer; w: number; h: number } {
  const { width: w, height: h } = bmp;
  try {
    const ctx = new OffscreenCanvas(w, h).getContext('2d', { willReadFrequently: true });
    if (!ctx) throw new Error('No canvas.');
    ctx.drawImage(bmp, 0, 0);
    return { data: ctx.getImageData(0, 0, w, h).data.buffer, w, h };
  } finally {
    bmp.close();
  }
}

self.onmessage = async (e: MessageEvent<Job>) => {
  const { id, bytes, resizeWidth, resizeHeight, pixels } = e.data;
  if (e.data.bmp) {
    try {
      const out = await createImageBitmap(e.data.bmp, { resizeWidth, resizeHeight, resizeQuality: 'high' });
      if (pixels) {
        const px = read(out);
        post({ id, ...px }, [px.data]);
      } else post({ id, bmp: out }, [out]);
    } catch (err) {
      post({ id, error: String(err) }, []);
    } finally {
      e.data.bmp.close();
    }
    return;
  }
  try {
    const blob = new Blob([bytes]);
    const opts: ImageBitmapOptions = { imageOrientation: 'from-image' };
    if (resizeWidth) Object.assign(opts, { resizeWidth, resizeQuality: 'high' });
    if (resizeWidth && resizeHeight) opts.resizeHeight = resizeHeight;
    let bmp: ImageBitmap;
    try {
      bmp = await createImageBitmap(blob, opts);
    } catch {
      bmp = await createImageBitmap(blob, resizeWidth ? { resizeWidth } : undefined);
    }
    if (pixels) {
      const px = read(bmp);
      post({ id, ...px, bytes }, [px.data, bytes]);
      return;
    }
    post({ id, bmp, bytes }, [bmp, bytes]);
  } catch (err) {
    post({ id, error: String(err), bytes }, [bytes]);
  }
};
