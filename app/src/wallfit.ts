// How big a wall's pictures and videos have to be to look sharp in their piece
// (Wall, Mosaic, Breathing grid, Pulse, Parallax). A 40-megapixel photo in a
// tile of 400 px costs as much as one that fills the screen, and a 4K video
// more: pictures are decoded at the size they are shown at, small tiles play
// the small preview clip. Pure rules; the drawing is components/gridmedia.tsx.

/** The size a piece is shown at (CSS px; the biggest it gets, where it grows and shrinks). */
export interface Shown { w: number; h: number }

/** A preview clip may be stretched this much before the video itself plays. */
export const CLIP_STRETCH = 1.25;
/** …and one that already plays this much: starting over is worse than a little softness. */
export const CLIP_STRETCH_ON = 1.45;
/** A thumbnail may be stretched this much. */
export const THUMB_STRETCH = 1.1;
/** The longest side of a preview clip made now, and of a thumbnail (px). What a file really has is looked at once it is loaded. */
export const CLIP_LONG = 960;
export const THUMB_LONG = 640;

/** The longest side (screen pixels) a picture of this shape needs to cover the piece sharply. */
export function coverNeed(box: Shown, aspect: number, dpr = 1): number {
  const a = Number.isFinite(aspect) && aspect > 0 ? aspect : 1;
  const w = Math.max(box.w, box.h * a);
  return Math.ceil(Math.max(w, w / a) * dpr);
}

/** The longest side of the file itself; 0 = not known. */
export const longSide = (i: { width?: number | null; height?: number | null }) => (i.width && i.height ? Math.max(i.width, i.height) : 0);

/**
 * Would a small copy (`copy` px long; 0 = made now, at most `most`) look soft at `need` px? Never when the file
 * itself isn't bigger than the copy: there is nothing sharper.
 */
export function tooSoft(need: number, copy: number, most: number, natural: number, stretch: number): boolean {
  const long = copy || (natural ? Math.min(most, natural) : most);
  return need > long * stretch && !(natural && natural <= long * 1.1);
}

/** A few pictures are fetched and decoded at a time (a new wall asks for dozens at once). */
export class Turns {
  private busy = 0;
  private waiting: (() => void)[] = [];
  constructor(private readonly most: number) {}
  async run<T>(job: () => Promise<T>): Promise<T> {
    if (this.busy >= this.most) await new Promise<void>((go) => this.waiting.push(go));
    else this.busy++;
    try {
      return await job();
    } finally {
      const next = this.waiting.shift();
      if (next) next();
      else this.busy--;
    }
  }
}
