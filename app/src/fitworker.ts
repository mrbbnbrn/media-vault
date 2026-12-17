// Decodes a picture and makes it fit into a square of `max` pixels, away from
// the window's thread (fitpicture.ts): the 3D layers' pixels when preparing, the
// museum's and the river's pictures. Its real size comes back with it, so nothing
// has to decode the whole picture a second time just to learn that.
//
// In:  { id, bytes: ArrayBuffer (transferred), max, flipY?, pixels? }
// Out: { id, natural: { w, h }, bmp } (transferred), with `pixels`:
//      { id, natural, data: ArrayBuffer (RGBA), w, h }; or { id, error }

export {};

interface Job {
  id: number;
  bytes: ArrayBuffer;
  max: number;
  flipY?: boolean;
  pixels?: boolean;
}

const post = (msg: unknown, transfer: Transferable[] = []) => (self as unknown as Worker).postMessage(msg, transfer);

self.onmessage = async (e: MessageEvent<Job>) => {
  const { id, bytes, max, flipY, pixels } = e.data;
  let bmp: ImageBitmap | null = null;
  try {
    // Turned as the file says first; resized and flipped from there.
    bmp = await createImageBitmap(new Blob([bytes]), { imageOrientation: 'from-image' });
    const natural = { w: bmp.width, h: bmp.height };
    const k = Math.min(1, max / Math.max(natural.w, natural.h, 1));
    if (k < 1 || flipY) {
      const opts: ImageBitmapOptions = {};
      if (k < 1) Object.assign(opts, { resizeWidth: Math.max(1, Math.round(natural.w * k)), resizeHeight: Math.max(1, Math.round(natural.h * k)), resizeQuality: 'high' });
      if (flipY) opts.imageOrientation = 'flipY';
      const small = await createImageBitmap(bmp, opts);
      bmp.close();
      bmp = small;
    }
    if (pixels) {
      const { width: w, height: h } = bmp;
      const c = new OffscreenCanvas(w, h);
      const ctx = c.getContext('2d', { willReadFrequently: true });
      if (!ctx) throw new Error('No canvas.');
      ctx.drawImage(bmp, 0, 0);
      bmp.close();
      bmp = null;
      const data = ctx.getImageData(0, 0, w, h).data.buffer;
      post({ id, natural, data, w, h }, [data]);
      return;
    }
    post({ id, natural, bmp }, [bmp]);
  } catch (err) {
    bmp?.close();
    post({ id, error: String(err) });
  }
};
