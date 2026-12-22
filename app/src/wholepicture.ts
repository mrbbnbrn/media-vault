// A whole picture out of its file, for the parts of the app that work on one (the editor, the upscaler, saving
// it turned…). The web engine holds the file in its own memory for that. When there is no room, it says so only
// as "could not be read" or "could not be decoded": here that gets a name people understand.

export const NO_MEMORY = "There isn't enough free memory for it right now. Close a few programs or tabs and try again.";

/** Did it fail for want of memory? A file the engine couldn't hold can't be read back either. */
export async function noRoom(blob: Blob, e: unknown): Promise<boolean> {
  if (e instanceof RangeError || (e instanceof DOMException && ['NotReadableError', 'QuotaExceededError'].includes(e.name))) return true;
  try {
    await blob.slice(-1).arrayBuffer();
    return false;
  } catch {
    return true;
  }
}

/** The bytes of a file the engine holds. */
export async function bytesOfBlob(blob: Blob): Promise<ArrayBuffer> {
  try {
    return await blob.arrayBuffer();
  } catch {
    throw new Error(NO_MEMORY);
  }
}

/** The picture at its full size, turned upright as its file says. */
export async function wholePicture(blob: Blob): Promise<ImageBitmap> {
  try {
    return await createImageBitmap(blob, { imageOrientation: 'from-image' });
  } catch {
    try {
      return await createImageBitmap(blob);
    } catch (e) {
      throw (await noRoom(blob, e)) ? new Error(NO_MEMORY) : e;
    }
  }
}

/** The answer to a request, as a file the engine holds. */
export async function fetchBlob(src: string): Promise<Blob> {
  const r = await fetch(src);
  if (!r.ok) throw new Error(`couldn't read it (${r.status})`);
  try {
    return await r.blob();
  } catch {
    throw new Error(NO_MEMORY);
  }
}
