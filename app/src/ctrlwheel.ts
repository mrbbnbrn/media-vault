// Ctrl + mouse wheel over the grid, and a pinch on the touchpad (the browser
// sends that as wheel turns with Ctrl, with no key pressed).
//
// A wheel listener that may stop the turn (preventDefault) makes every scroll
// wait for the window's thread. So the one that counts only listens, and the
// one that stops the page's own zoom is there only while Ctrl is down, and for
// a moment after a pinch was seen. (In the app the page can't zoom anyway:
// Tauri switches WebView2's Ctrl + wheel and pinch zoom off. This is for the
// browser demo and for safety.)

/** This much turning is one step (a wheel notch is 100, a pinch comes in small bits). */
const STEP = 40;
/** After the last turn seen without the key, the page's zoom stays off this long (ms). */
const PINCH_MS = 500;

/** Calls `step(1)` (more, smaller items) or `step(-1)`. Returns what takes it off again. */
export function ctrlWheel(el: HTMLElement, step: (by: 1 | -1) => void): () => void {
  let acc = 0;
  let held = false;
  let guarded = false;
  let timer: ReturnType<typeof setTimeout> | null = null;
  const stop = (e: WheelEvent) => {
    if (e.ctrlKey) e.preventDefault();
  };
  const guard = () => {
    const on = held || timer != null;
    if (on === guarded) return;
    guarded = on;
    if (on) el.addEventListener('wheel', stop, { passive: false });
    else el.removeEventListener('wheel', stop);
  };
  const rest = () => {
    if (timer) clearTimeout(timer);
    timer = null;
  };
  const onWheel = (e: WheelEvent) => {
    if (!e.ctrlKey) return;
    if (!held) {
      rest();
      timer = setTimeout(() => {
        timer = null;
        guard();
      }, PINCH_MS);
      guard();
    }
    acc += e.deltaY;
    if (Math.abs(acc) < STEP) return;
    const by = acc > 0 ? 1 : -1;
    acc = 0;
    step(by);
  };
  const onKey = (e: KeyboardEvent) => {
    // (Any key says whether Ctrl is down: it may have gone down in another window.)
    held = e.type === 'keydown' ? e.key === 'Control' || e.ctrlKey : e.key === 'Control' ? false : e.ctrlKey;
    guard();
  };
  const onBlur = () => {
    held = false;
    guard();
  };
  el.addEventListener('wheel', onWheel, { passive: true });
  window.addEventListener('keydown', onKey, true);
  window.addEventListener('keyup', onKey, true);
  window.addEventListener('blur', onBlur);
  return () => {
    rest();
    held = false;
    guard();
    el.removeEventListener('wheel', onWheel);
    window.removeEventListener('keydown', onKey, true);
    window.removeEventListener('keyup', onKey, true);
    window.removeEventListener('blur', onBlur);
  };
}
