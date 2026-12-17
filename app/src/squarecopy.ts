// A frame stretched to a square at the size a model wants (RGBA), with one
// canvas per size kept for the next frame (used in the video workers).

export function squareCopier(w: number, h: number): (rgba: Uint8ClampedArray, side: number) => Uint8ClampedArray {
  const pic = new OffscreenCanvas(w, h);
  const from = pic.getContext('2d', { willReadFrequently: true });
  if (!from) throw new Error('No canvas here.');
  const sizes = new Map<number, OffscreenCanvasRenderingContext2D>();
  return (rgba, side) => {
    from.putImageData(new ImageData(rgba as Uint8ClampedArray<ArrayBuffer>, w, h), 0, 0);
    let to = sizes.get(side);
    if (!to) {
      to = new OffscreenCanvas(side, side).getContext('2d', { willReadFrequently: true }) ?? undefined;
      if (!to) throw new Error('No canvas here.');
      to.imageSmoothingQuality = 'high';
      sizes.set(side, to);
    }
    to.drawImage(pic, 0, 0, side, side);
    return to.getImageData(0, 0, side, side).data;
  };
}
