// Originals in formats the window can't show itself (HEIC, HEIF, TIFF pictures;
// MOV, MKV, 3GP, AVI, TS … videos), from the phone or added on this PC. They
// are kept untouched as their own items, and a viewable copy (JPEG / MP4) is
// made next to them (transfer/playable.rs, the same lists; viewable.rs). Tiles
// draw a calm placeholder for them; the viewer offers to open the copy.

const PICTURE_EXT = ['heic', 'heif', 'hif', 'tif', 'tiff'];
const VIDEO_EXT = ['mov', 'mkv', '3gp', '3g2', 'avi', 'ts', 'mts', 'm2ts', 'wmv', 'flv', 'mpg', 'mpeg'];
/** The window shows these, but ones from the phone got a copy all the same (and no thumbnail of their own). */
const COPIED_EXT = ['avif', 'bmp'];
/** Pictures that older builds kept as plain files. */
const PICTURE_NOW = ['jfif', 'jpe', 'apng'];

interface Named { kind: string; ext?: string | null; name?: string; thumb?: string | null; size?: number }

const typeOf = (it: Named) => (it.ext || extOf(it.name ?? '')).toLowerCase();

/** An item drawn as a placeholder: an original whose viewable copy is shown instead. */
export function isPhoneOriginal(it: Named): boolean {
  const ext = typeOf(it);
  if (it.kind === 'image') return PICTURE_EXT.includes(ext) || (COPIED_EXT.includes(ext) && it.thumb === 'failed');
  if (it.kind === 'video') return VIDEO_EXT.includes(ext);
  return false;
}

/** "Make a viewable copy" makes sense for it: such an original, or one an older build kept as a plain file. */
export function canMakeViewable(it: Named): boolean {
  if (it.kind !== 'file') return isPhoneOriginal(it);
  const ext = typeOf(it);
  // A small .ts file is program code, not a recording.
  if (ext === 'ts' && (it.size ?? 0) < 1_000_000) return false;
  return [...PICTURE_EXT, ...VIDEO_EXT, ...COPIED_EXT, ...PICTURE_NOW].includes(ext);
}

/** What "Make a viewable copy" says ('' = nothing to say: the jobs ring shows it). */
export function viewableText(a: { copying: number; shown: number; already: number; noTool: boolean }): string {
  const n = (k: number, one: string, more: string) => `${k.toLocaleString()} ${k === 1 ? one : more}`;
  const parts = [
    a.shown > 0 && n(a.shown, 'file is an ordinary picture or video now', 'files are ordinary pictures and videos now'),
    a.copying > 0 && `Making ${n(a.copying, 'viewable copy', 'viewable copies')} next to the original${a.copying === 1 ? '' : 's'}`,
    a.already > 0 && n(a.already, 'already has a viewable copy', 'already have a viewable copy'),
    a.noTool && "The video tool isn't installed, so no copies can be made",
  ].filter(Boolean);
  return parts.length ? `${parts.join('. ')}.` : 'There is nothing to make a viewable copy of.';
}

function extOf(name: string): string {
  const dot = name.lastIndexOf('.');
  return dot > 0 ? name.slice(dot + 1) : '';
}

/** The file type as a short badge ("HEIC", "MOV"). */
export function typeBadge(it: { ext?: string | null; name?: string }): string {
  return (it.ext || extOf(it.name ?? '')).toUpperCase().slice(0, 5);
}

/** The name the playable copy gets ("IMG_0001.HEIC" → "IMG_0001.jpg"). */
export function copyName(it: { kind: string; name: string }): string {
  const stem = it.name.includes('.') ? it.name.slice(0, it.name.lastIndexOf('.')) : it.name;
  return `${stem.trim() ? stem : 'Converted'}.${it.kind === 'video' ? 'mp4' : 'jpg'}`;
}
