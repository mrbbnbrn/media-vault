// A small stand-in for the web page, enough for React and the library screen to
// run in node: elements, events (capture and bubbling), the selectors the code
// uses, focus, and made-up sizes (a 1800 × 900 page whose grid scrolls). For the
// tests that check what the library window does, not how it looks.
/* eslint-disable @typescript-eslint/no-explicit-any */

interface Listener { fn: any; capture: boolean; once: boolean }
const wantsCapture = (o: any) => (typeof o === 'boolean' ? o : !!o?.capture);

class Target {
  listeners = new Map<string, Listener[]>();
  parentNode: any = null;

  addEventListener(type: string, fn: any, o?: any) {
    const capture = wantsCapture(o);
    const list = this.listeners.get(type) ?? [];
    if (!fn || list.some((x) => x.fn === fn && x.capture === capture)) return;
    this.listeners.set(type, [...list, { fn, capture, once: !!o?.once }]);
  }

  removeEventListener(type: string, fn: any, o?: any) {
    const capture = wantsCapture(o);
    this.listeners.set(type, (this.listeners.get(type) ?? []).filter((x) => x.fn !== fn || x.capture !== capture));
  }

  run(e: FakeEvent, capture: boolean) {
    for (const l of this.listeners.get(e.type) ?? []) {
      if (l.capture !== capture) continue;
      if (l.once) this.removeEventListener(e.type, l.fn, l.capture);
      e.currentTarget = this;
      if (typeof l.fn === 'function') l.fn.call(this, e);
      else l.fn.handleEvent(e);
      if (e.stoppedNow) return;
    }
  }

  dispatchEvent(e: FakeEvent): boolean {
    e.target ??= this;
    const path: Target[] = [];
    for (let n: any = this; n; n = n.parentNode) path.push(n);
    if (path.includes(page.doc) && !path.includes(page.win)) path.push(page.win);
    for (const t of [...path].reverse()) {
      t.run(e, true);
      if (e.stopped) return !e.defaultPrevented;
    }
    for (const t of e.bubbles ? path : path.slice(0, 1)) {
      t.run(e, false);
      if (e.stopped) break;
    }
    return !e.defaultPrevented;
  }
}

class FakeEvent {
  target: any = null;
  currentTarget: any = null;
  bubbles = true;
  cancelable = true;
  defaultPrevented = false;
  stopped = false;
  stoppedNow = false;
  timeStamp = performance.now();
  isTrusted = true;
  eventPhase = 0;
  ctrlKey = false;
  shiftKey = false;
  altKey = false;
  metaKey = false;
  repeat = false;
  button = 0;
  buttons = 0;
  clientX = 0;
  clientY = 0;
  relatedTarget = null;
  key = '';
  code = '';
  constructor(public type: string, o: Record<string, unknown> = {}) {
    Object.assign(this, o);
  }
  preventDefault() { this.defaultPrevented = true; }
  stopPropagation() { this.stopped = true; }
  stopImmediatePropagation() { this.stopped = this.stoppedNow = true; }
  getModifierState() { return false; }
}

class FakeNode extends Target {
  nodeType = 1;
  nodeName = '';
  childNodes: any[] = [];
  ownerDocument: any = page.doc;
  get firstChild() { return this.childNodes[0] ?? null; }
  get lastChild() { return this.childNodes.at(-1) ?? null; }
  sibling(step: number) { return this.parentNode?.childNodes[this.parentNode.childNodes.indexOf(this) + step] ?? null; }
  get nextSibling() { return this.sibling(1); }
  get previousSibling() { return this.sibling(-1); }
  get previousElementSibling() {
    let p = this.previousSibling;
    while (p && p.nodeType !== 1) p = p.previousSibling;
    return p;
  }
  get parentElement() { return this.parentNode?.nodeType === 1 ? this.parentNode : null; }
  get isConnected() { return page.doc.contains(this); }
  insertBefore(c: any, before: any) {
    c.parentNode?.removeChild(c);
    const at = before ? this.childNodes.indexOf(before) : this.childNodes.length;
    this.childNodes.splice(at, 0, c);
    c.parentNode = this;
    return c;
  }
  appendChild(c: any) { return this.insertBefore(c, null); }
  removeChild(c: any) {
    const at = this.childNodes.indexOf(c);
    if (at < 0) throw new Error('not a child');
    if (c.contains(page.active)) page.active = null;
    this.childNodes.splice(at, 1);
    c.parentNode = null;
    return c;
  }
  contains(o: any): boolean {
    for (let n = o; n; n = n.parentNode) if (n === this) return true;
    return false;
  }
  get textContent(): string { return this.childNodes.map((c) => c.textContent).join(''); }
  set textContent(v: string) {
    for (const c of this.childNodes) c.parentNode = null;
    this.childNodes = [];
    if (v) this.appendChild(new FakeText(v));
  }
  getRootNode() { return page.doc; }
  compareDocumentPosition() { return 0; }
}

class FakeText extends FakeNode {
  constructor(public data: string, type = 3) {
    super();
    this.nodeType = type;
    this.nodeName = '#text';
  }
  get nodeValue() { return this.data; }
  set nodeValue(v: string) { this.data = v; }
  get textContent(): string { return this.nodeType === 3 ? this.data : ''; }
  set textContent(v: string) { this.data = v; }
}

// ---- selectors: tag, #id, .class, [attr], [attr="x"], [attr^="x"], :not(), :scope, :disabled, child and descendant ----

type Test = (e: any, scope: any) => boolean;
const PARTS: [RegExp, (m: RegExpExecArray) => Test][] = [
  [/^\*/, () => () => true],
  [/^[a-zA-Z][\w-]*/, (m) => (e) => e.tagName === m[0].toUpperCase()],
  [/^#([\w-]+)/, (m) => (e) => e.getAttribute('id') === m[1]],
  [/^\.([\w-]+)/, (m) => (e) => e.classList.contains(m[1])],
  [/^\[([\w-]+)(?:(\^?=)"?([^"\]]*)"?)?\]/, (m) => (e) => {
    const v = e.getAttribute(m[1]);
    return v != null && (!m[2] || (m[2] === '=' ? v === m[3] : v.startsWith(m[3])));
  }],
  [/^:not\(([^)]*)\)/, (m) => {
    const t = simple(m[1]);
    return (e, scope) => !t(e, scope);
  }],
  [/^:scope/, () => (e, scope) => e === scope],
  [/^:disabled/, () => (e) => e.hasAttribute('disabled')],
];
function simple(text: string): Test {
  const tests: Test[] = [];
  for (let rest = text; rest;) {
    const part = PARTS.map(([rx, make]) => ({ m: rx.exec(rest), make })).find((x) => x.m);
    if (!part) throw new Error(`selector not known here: ${text}`);
    tests.push(part.make(part.m!));
    rest = rest.slice(part.m![0].length);
  }
  return (e, scope) => e?.nodeType === 1 && tests.every((t) => t(e, scope));
}
const compiled = new Map<string, Test>();
function selector(text: string): Test {
  const known = compiled.get(text);
  if (known) return known;
  const any = text.split(',').map((one): Test => {
    const steps = one.trim().replace(/\s*>\s*/g, ' >').split(/\s+/).map((s) => ({ child: s.startsWith('>'), test: simple(s.replace(/^>/, '')) }));
    const from = (e: any, at: number, scope: any): boolean => {
      if (!steps[at].test(e, scope)) return false;
      if (at === 0) return true;
      for (let p = e.parentNode; p; p = steps[at].child ? null : p.parentNode) if (from(p, at - 1, scope)) return true;
      return false;
    };
    return (e, scope) => from(e, steps.length - 1, scope);
  });
  const all: Test = (e, scope) => any.some((t) => t(e, scope));
  compiled.set(text, all);
  return all;
}

const px = (v: unknown) => {
  const n = parseFloat(String(v ?? ''));
  return Number.isFinite(n) ? n : null;
};

class FakeElement extends FakeNode {
  tagName: string;
  namespaceURI = 'http://www.w3.org/1999/xhtml';
  attrs = new Map<string, string>();
  scrollLeft = 0;
  top = 0;
  value: any = '';
  kept: any = '';
  selectionStart = 0;
  selectionEnd = 0;
  get defaultValue() { return this.kept; }
  set defaultValue(v: any) {
    this.kept = v;
    if (this.tagName === 'TEXTAREA') this.textContent = v; // (its text, like in a page)
  }
  checked = false;
  styles: any;
  constructor(tag: string) {
    super();
    this.tagName = this.nodeName = tag.toUpperCase();
  }
  // (Scrolling is told a moment later, as in the browser.)
  get scrollTop() { return this.top; }
  set scrollTop(v: number) {
    const to = Math.max(0, v);
    if (to === this.top) return;
    this.top = to;
    setTimeout(() => this.dispatchEvent(new FakeEvent('scroll', { bubbles: false })), 1);
  }
  get localName() { return this.tagName.toLowerCase(); }
  getAttribute(k: string) { return this.attrs.get(k.toLowerCase()) ?? null; }
  setAttribute(k: string, v: unknown) { this.attrs.set(k.toLowerCase(), String(v)); }
  hasAttribute(k: string) { return this.attrs.has(k.toLowerCase()); }
  removeAttribute(k: string) { this.attrs.delete(k.toLowerCase()); }
  setAttributeNS(_: unknown, k: string, v: unknown) { this.setAttribute(k, v); }
  getAttributeNames() { return [...this.attrs.keys()]; }
  get attributes() { return [...this.attrs].map(([name, value]) => ({ name, value })); }
  get id() { return this.getAttribute('id') ?? ''; }
  set id(v: string) { this.setAttribute('id', v); }
  get className() { return this.getAttribute('class') ?? ''; }
  set className(v: string) { this.setAttribute('class', v); }
  get type() { return this.getAttribute('type') ?? (this.tagName === 'INPUT' ? 'text' : ''); }
  set type(v: string) { this.setAttribute('type', v); }
  get src() { return this.getAttribute('src') ?? ''; }
  set src(v: string) { this.setAttribute('src', v); }
  get disabled() { return this.hasAttribute('disabled'); }
  get classList() {
    const all = new Set(this.className.split(/\s+/).filter(Boolean));
    const save = () => this.setAttribute('class', [...all].join(' '));
    return {
      contains: (c: string) => all.has(c),
      add: (...cs: string[]) => { cs.forEach((c) => all.add(c)); save(); },
      remove: (...cs: string[]) => { cs.forEach((c) => all.delete(c)); save(); },
      toggle: (c: string, on = !all.has(c)) => { if (on) all.add(c); else all.delete(c); save(); },
    };
  }
  get dataset(): any {
    const name = (k: string) => `data-${k.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`)}`;
    return new Proxy({}, {
      get: (_, k) => this.getAttribute(name(String(k))) ?? undefined,
      set: (_, k, v) => { this.setAttribute(name(String(k)), v); return true; },
    });
  }
  get style(): any { return (this.styles ??= Object.create({ setProperty() {}, removeProperty() {} })); }
  all(test: Test, first: boolean): any[] {
    const out: any[] = [];
    const walk = (n: any) => {
      for (const c of n.childNodes) {
        if (c.nodeType !== 1) continue;
        if (test(c, this)) out.push(c);
        if (first && out.length) return;
        walk(c);
        if (first && out.length) return;
      }
    };
    walk(this);
    return out;
  }
  querySelectorAll(s: string) { return this.all(selector(s), false); }
  querySelector(s: string) { return this.all(selector(s), true)[0] ?? null; }
  matches(s: string) { return selector(s)(this, this); }
  closest(s: string) {
    const t = selector(s);
    for (let n: any = this; n && n.nodeType === 1; n = n.parentNode) if (t(n, this)) return n;
    return null;
  }
  get children() { return this.childNodes.filter((c) => c.nodeType === 1); }
  /** A drop-down's choices. */
  get options() { return this.querySelectorAll('option'); }
  // Sizes: the page is 1800 × 900, anything else is as big as its style says (or 200 × 40), and what is
  // inside the page moves with its scroll position.
  getBoundingClientRect() {
    const main = this.tagName === 'MAIN';
    const sc = main ? null : this.parentElement?.closest('main');
    const grid = this.parentElement?.classList.contains('mgrid') ? this.parentElement.getBoundingClientRect() : null;
    const left = (px(this.styles?.left) ?? 0) + (grid?.left ?? 0);
    const top = (px(this.styles?.top) ?? 0) + (grid ? grid.top : sc ? -sc.scrollTop : 0);
    const width = main ? 1800 : px(this.styles?.width) || 200;
    const height = main ? 900 : px(this.styles?.height) || 40;
    return { left, top, width, height, right: left + width, bottom: top + height, x: left, y: top };
  }
  get clientWidth() { return 1800; }
  get clientHeight() { return 900; }
  get clientTop() { return 0; }
  get clientLeft() { return 0; }
  get offsetWidth() { return 100; }
  get offsetHeight() { return 40; }
  get scrollHeight() { return 5000; }
  focus() { if (!this.disabled) page.active = this; }
  blur() { if (page.active === this) page.active = null; }
  click() { this.dispatchEvent(new FakeEvent('click')); }
  remove() { this.parentNode?.removeChild(this); }
  select() {}
  scrollIntoView() {}
  setPointerCapture() {}
  releasePointerCapture() {}
  animate() { return { finished: Promise.resolve(), cancel() {} }; }
  play() { return Promise.resolve(); }
  pause() {}
  load() {}
  get paused() { return true; }
  getContext() { return null; }
}
class FakeImage extends FakeElement {
  complete = false;
  naturalWidth = 0;
  naturalHeight = 0;
  constructor() { super('img'); }
  decode() { return new Promise(() => {}); }
}
class FakeVideo extends FakeElement {
  readyState = 0;
  duration = NaN;
  currentTime = 0;
  constructor() { super('video'); }
}
class FakeIframe extends FakeElement {}
class FakeSelect extends FakeElement {
  selectedIndex = -1;
  get options() { return this.all((e) => e.tagName === 'OPTION', false); }
}

class FakeDocument extends FakeNode {
  hidden = false;
  visibilityState = 'visible';
  fullscreenElement = null;
  // (React looks for it to know that `input` events exist.)
  oninput = null;
  documentElement: any;
  body: any;
  defaultView: any = null;
  constructor() {
    super();
    this.nodeType = 9;
    this.nodeName = '#document';
  }
  createElement(tag: string): any {
    const t = tag.toLowerCase();
    return t === 'img' ? new FakeImage() : t === 'video' || t === 'audio' ? new FakeVideo() : t === 'select' ? new FakeSelect('select') : new FakeElement(t);
  }
  createElementNS(ns: string, tag: string) { return Object.assign(this.createElement(tag), { namespaceURI: ns }); }
  createTextNode(d: string) { return new FakeText(String(d)); }
  createComment(d: string) { return new FakeText(d, 8); }
  get activeElement() { return page.active?.isConnected ? page.active : this.body; }
  getElementById(id: string) { return this.documentElement.querySelector(`#${id}`); }
  querySelector(s: string) { return this.documentElement.querySelector(s); }
  querySelectorAll(s: string) { return this.documentElement.querySelectorAll(s); }
  elementFromPoint() { return page.under; }
}

/** The page: its document and window, what has the focus, and what is under the pointer (set by the test). */
export const page: { doc: any; win: any; active: any; under: any } = { doc: null, win: globalThis, active: null, under: null };

/** Make `window`, `document` and the rest. Call it before React or anything of the app is imported. */
export function makePage() {
  const win = page.win;
  const t = new Target();
  for (const k of ['addEventListener', 'removeEventListener', 'dispatchEvent', 'run'] as const) win[k] = (t as any)[k].bind(win);
  win.listeners = t.listeners;
  const doc = (page.doc = new FakeDocument());
  doc.ownerDocument = null;
  doc.defaultView = win;
  doc.documentElement = doc.appendChild(doc.createElement('html'));
  doc.body = doc.documentElement.appendChild(doc.createElement('body'));
  class Watcher { observe() {} unobserve() {} disconnect() {} }
  const store = new Map<string, string>();
  Object.assign(win, {
    window: win, self: win, document: doc, innerWidth: 1800, innerHeight: 900, devicePixelRatio: 1,
    requestAnimationFrame: (f: (t: number) => void) => setTimeout(() => f(performance.now()), 4),
    cancelAnimationFrame: (x: any) => clearTimeout(x),
    ResizeObserver: Watcher, IntersectionObserver: Watcher, MutationObserver: Watcher,
    Node: FakeNode, Element: FakeElement, HTMLElement: FakeElement, HTMLImageElement: FakeImage, HTMLVideoElement: FakeVideo, HTMLIFrameElement: FakeIframe, Image: FakeImage,
    Event: FakeEvent, MouseEvent: FakeEvent, KeyboardEvent: FakeEvent, PointerEvent: FakeEvent,
    getComputedStyle: () => ({ overflowY: 'auto', getPropertyValue: () => '' }),
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    location: { search: '', href: 'http://x/', origin: 'http://x', reload() {} },
    Worker: class { postMessage() {} terminate() {} addEventListener() {} },
  });
  Object.defineProperty(win, 'localStorage', { configurable: true, value: {
    getItem: (k: string) => store.get(k) ?? null, setItem: (k: string, v: string) => void store.set(k, v), removeItem: (k: string) => void store.delete(k),
  } });
}

export const event = (type: string, o: Record<string, unknown> = {}) => new FakeEvent(type, o);
