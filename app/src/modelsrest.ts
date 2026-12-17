// While a viewer is open the 3D models stay loaded; when the last one closes,
// those that keep much of the graphics card are freed a few seconds later
// (gpuroom.rs `models_rest`), so other programs get the memory back.

import { api, inTauri } from './api';

let open = 0;

/** A viewer opened; call what it returns when it closes. */
export function viewerIsOpen(): () => void {
  open += 1;
  if (open === 1 && inTauri) api.modelsRest(false).catch(() => {});
  let closed = false;
  return () => {
    if (closed) return;
    closed = true;
    open -= 1;
    if (open === 0 && inTauri) api.modelsRest(true).catch(() => {});
  };
}
