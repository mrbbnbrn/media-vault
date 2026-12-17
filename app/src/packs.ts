/**
 * Why an AI download (faces, upscaler, 3D models) can't be used, in words that
 * say what to do. `problem` is what the app found (null = nothing is there),
 * `get` the sentence that says where that download is.
 *
 * The part all of them share (MediaVault-runtime-windows.zip) has its own
 * sentence from the app: then the download itself is fine, and asking for it
 * again would send people the wrong way.
 */
export function packText(problem: string | null | undefined, get: string): string {
  if (!problem || /isn't installed/.test(problem)) return get;
  return /incomplete/.test(problem) ? `${problem} ${get}` : problem;
}
