// What the window remembers about the open vault (names, places, colours, faces…)
// goes when it closes. Each module that keeps something by item or folder number,
// or by name, says here how to forget it; App runs the whole list when the vault
// locks or closes. Numbers start at 1 in every vault, so anything left over would
// also be taken for another vault's item.
//
//   onVaultClosed(() => cache.clear());
//
// (Modules that must stop work at once, like the picture cache, listen to
// `onLocked` from api.ts themselves.)

const list = new Set<() => void>();

/** Run `forget` whenever the vault locks or closes. Returns how to take it off again. */
export function onVaultClosed(forget: () => void): () => void {
  list.add(forget);
  return () => list.delete(forget);
}

/** The vault closed: everything registered forgets (one that fails doesn't keep the others from it). */
export function forgetVault() {
  for (const f of [...list]) {
    try {
      f();
    } catch (e) {
      console.error(e);
    }
  }
}
