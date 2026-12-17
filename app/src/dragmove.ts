// Moving things by dragging them onto folders: items from the grid, folders
// from the sidebar tree, the pinned list and folder cards. Pointer based, so
// it works alongside files dropped in from Windows. Any element with
// data-drop="folder:<id>" or "folder:top" is a target. (The library's page itself
// isn't: letting go over empty space must never move anything.)

export interface MoveDrag {
  /** Text next to the pointer, given the target under it (or null). */
  label: (target: string | null) => string;
  /** Can it go there? Targets that say no are not highlighted. */
  canDrop?: (target: string) => boolean;
  /** Targets with data-order: the top/bottom edge means "put it before/after" instead of "into". */
  edges?: boolean;
  /** `order` is the target's data-order (sidebar tree: the folder id; pinned list: "pin:<id>"). */
  onDrop: (target: string, edge: 'before' | 'after' | null, order: string | null) => void;
}

export function startMoveDrag(e: React.PointerEvent, opts: MoveDrag) {
  if (e.button !== 0) return;
  const x0 = e.clientX;
  const y0 = e.clientY;
  let active = false;
  let over: HTMLElement | null = null;
  let edge: 'before' | 'after' | null = null;
  let ghost: HTMLDivElement | null = null;
  let last: PointerEvent | null = null;
  let scrollTimer: ReturnType<typeof setInterval> | null = null;
  // Near the top or bottom of a scrolling list (the sidebar, the grid): it scrolls by itself.
  const autoScroll = () => {
    if (!last) return;
    const under = document.elementFromPoint(last.clientX, last.clientY) as HTMLElement | null;
    let sc: HTMLElement | null = under;
    while (sc && !(sc.scrollHeight > sc.clientHeight + 2 && /(auto|scroll)/.test(getComputedStyle(sc).overflowY))) sc = sc.parentElement;
    if (!sc) return;
    const r = sc.getBoundingClientRect();
    const zone = Math.min(60, r.height / 4);
    const dy = last.clientY < r.top + zone ? -(r.top + zone - last.clientY) : last.clientY > r.bottom - zone ? last.clientY - (r.bottom - zone) : 0;
    if (dy) {
      sc.scrollTop += Math.sign(dy) * Math.ceil(Math.abs(dy) / 3 + 2);
      move(last, true);
    }
  };
  const move = (ev: PointerEvent, again = false) => {
    if (!again) last = ev;
    if (!active && Math.hypot(ev.clientX - x0, ev.clientY - y0) < 7) return;
    if (!active) {
      active = true;
      ghost = document.createElement('div');
      ghost.className = 'drag-ghost';
      document.body.appendChild(ghost);
      document.body.classList.add('dragging');
      scrollTimer = setInterval(autoScroll, 30);
      window.addEventListener('keydown', esc, true);
    }
    const hit = (document.elementFromPoint(ev.clientX, ev.clientY) as HTMLElement | null)?.closest<HTMLElement>('[data-drop^="folder:"]') ?? null;
    // Near the top or bottom edge of a sidebar folder: put it before / after it.
    let ed: 'before' | 'after' | null = null;
    if (opts.edges && hit?.dataset.order != null) {
      const r = hit.getBoundingClientRect();
      const f = (ev.clientY - r.top) / r.height;
      ed = f < 0.28 ? 'before' : f > 0.72 ? 'after' : null;
    }
    const el = hit && (ed || !opts.canDrop || opts.canDrop(hit.dataset.drop!)) ? hit : null;
    if (el !== over || ed !== edge) {
      over?.classList.remove('drop-over', 'drop-before', 'drop-after');
      el?.classList.add(ed ? `drop-${ed}` : 'drop-over');
      over = el;
      edge = el ? ed : null;
    }
    if (ghost) {
      ghost.style.left = `${ev.clientX + 14}px`;
      ghost.style.top = `${ev.clientY + 10}px`;
      ghost.textContent = edge ? 'Put it here' : opts.label(el?.dataset.drop ?? null);
    }
  };
  // Esc: the drag is called off and nothing moves.
  const esc = (ke: KeyboardEvent) => {
    if (ke.key !== 'Escape') return;
    ke.preventDefault();
    ke.stopPropagation();
    cancel();
  };
  // Let go of the button: dropped on the folder under the pointer (if any).
  const up = () => end(true);
  // Called off (pointercancel, e.g. dragout.ts handing over to a Windows drag
  // when the pointer leaves the window, or the window losing focus): nothing moves.
  const cancel = () => end(false);
  const end = (drop: boolean) => {
    if (scrollTimer) clearInterval(scrollTimer);
    scrollTimer = null;
    window.removeEventListener('keydown', esc, true);
    window.removeEventListener('pointermove', move);
    window.removeEventListener('pointerup', up);
    window.removeEventListener('pointercancel', cancel);
    window.removeEventListener('blur', cancel);
    over?.classList.remove('drop-over', 'drop-before', 'drop-after');
    ghost?.remove();
    document.body.classList.remove('dragging');
    if (drop && active && over?.dataset.drop) opts.onDrop(over.dataset.drop, edge, over.dataset.order ?? null);
    over = null;
    if (active) {
      // The end of a drag is not a click.
      const block = (ce: MouseEvent) => {
        ce.stopPropagation();
        ce.preventDefault();
      };
      window.addEventListener('click', block, { capture: true, once: true });
      setTimeout(() => window.removeEventListener('click', block, { capture: true }), 50);
    }
  };
  window.addEventListener('pointermove', move);
  window.addEventListener('pointerup', up);
  window.addEventListener('pointercancel', cancel);
  window.addEventListener('blur', cancel);
}

/** "folder:12" -> 12, "folder:top" -> null. */
export function targetFolder(target: string): number | null {
  return target === 'folder:top' ? null : Number(target.slice(7));
}
