// Read-only views for text and PDF files (decrypted in memory only).

import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { PDFDocumentProxy } from 'pdfjs-dist';
import { decodeText, drawPage, fetchBytes, forgetPage, openPdf } from '../docs';
import { pdfPage } from '../pdfpages';

export function TextView({ src, zoom, onError }: { src: string; zoom: number; onError: () => void }) {
  const [doc, setDoc] = useState<{ text: string; encoding: string; truncated: boolean } | null>(null);
  useEffect(() => {
    let live = true;
    fetchBytes(src)
      .then((b) => live && setDoc(decodeText(b)))
      .catch(() => live && onError());
    return () => {
      live = false;
    };
  }, [src]); // eslint-disable-line react-hooks/exhaustive-deps
  return (
    <div className="doc-scroll">
      {doc ? (
        <>
          {doc.truncated && <div className="doc-note">Showing the first 5 MB of a larger file.</div>}
          <pre className="textdoc" style={{ fontSize: `${15 * zoom}px` }}>{doc.text}</pre>
          <div className="doc-note">{doc.encoding}</div>
        </>
      ) : (
        <div className="doc-note"><span className="spinner small" /></div>
      )}
    </div>
  );
}

/** Pages this close to what shows are drawn ahead (px)… */
const DRAW_NEAR = 800;
/** …and ones further away than this let go of their pixels (a few screens; a long PDF would fill the memory). */
const FORGET_FAR = 3000;

/** Tells each page when it comes near and when it is far away (between the two it stays as it is). */
class PageWatch {
  private pages = new Map<Element, (near: boolean) => void>();
  private near: IntersectionObserver | null = null;
  private far: IntersectionObserver | null = null;

  start(root: HTMLElement) {
    this.near = new IntersectionObserver((es) => es.forEach((e) => e.isIntersecting && this.pages.get(e.target)?.(true)), { root, rootMargin: `${DRAW_NEAR}px` });
    this.far = new IntersectionObserver((es) => es.forEach((e) => !e.isIntersecting && this.pages.get(e.target)?.(false)), { root, rootMargin: `${FORGET_FAR}px` });
    for (const el of this.pages.keys()) this.observe(el);
  }
  stop() {
    this.near?.disconnect();
    this.far?.disconnect();
    this.near = this.far = null;
  }
  private observe(el: Element) {
    this.near?.observe(el);
    this.far?.observe(el);
  }
  add(el: Element, set: (near: boolean) => void): () => void {
    this.pages.set(el, set);
    this.observe(el);
    return () => {
      this.pages.delete(el);
      this.near?.unobserve(el);
      this.far?.unobserve(el);
    };
  }
}

function PdfPage({ doc, n, width, watch, shape }: { doc: PDFDocumentProxy; n: number; width: number; watch: PageWatch; shape: number }) {
  const ref = useRef<HTMLCanvasElement>(null);
  const box = useRef<HTMLDivElement>(null);
  const [near, setNear] = useState(n <= 2);
  /** Its height for its width, once drawn (it keeps its place while its pixels are gone). */
  const [own, setOwn] = useState<number | null>(null);
  const drawn = useRef(false);
  useEffect(() => (box.current ? watch.add(box.current, setNear) : undefined), [watch]);
  useEffect(() => {
    const canvas = ref.current;
    if (!canvas) return;
    if (!near) {
      if (drawn.current) forgetPage(doc, n, canvas);
      drawn.current = false;
      return;
    }
    let job: ReturnType<typeof drawPage> | null = null;
    const t = setTimeout(() => {
      drawn.current = true;
      job = drawPage(doc, n, canvas, width);
      job.done.then(() => canvas.width && setOwn(canvas.height / canvas.width)).catch(() => {});
    }, 60);
    return () => {
      clearTimeout(t);
      job?.cancel();
    };
  }, [near, doc, n, width]);
  return (
    <div ref={box} className="pdf-page" style={{ flex: 'none', width, height: width * (own ?? shape) }}>
      <canvas ref={ref} aria-label={`Page ${n}`} />
    </div>
  );
}

/** Space above a page when it is gone to (the viewer's top bar covers that much). */
const ABOVE = 70;

export function PdfView({ src, zoom, onError, item, onPage }: { src: string; zoom: number; onError: () => void;
  /** Its number in the vault: it opens at the page you were on (null: at the start). */
  item?: number | null;
  /** The page you are at, and how many there are. */
  onPage?: (page: number, of: number) => void }) {
  const [doc, setDoc] = useState<PDFDocumentProxy | null>(null);
  const [width, setWidth] = useState(800);
  const [shape, setShape] = useState(1.3);
  const scroller = useRef<HTMLDivElement>(null);
  /** The page you are at, and how far into it (a part of its height). */
  const at = useRef({ page: 1, part: 0 });
  const [page, setPage] = useState(1);
  const pageEls = () => scroller.current?.getElementsByClassName('pdf-page') as HTMLCollectionOf<HTMLElement> | undefined;
  /** Back to where `at` says. */
  const place = () => {
    const el = pageEls()?.[at.current.page - 1];
    if (el && scroller.current) scroller.current.scrollTop = at.current.page === 1 && at.current.part <= 0 ? 0 : el.offsetTop - ABOVE + at.current.part * el.offsetHeight;
  };
  const goTo = (n: number) => {
    if (!doc) return;
    at.current = { page: Math.max(1, Math.min(doc.numPages, n)), part: 0 };
    place();
  };
  const onScroll = () => {
    const els = pageEls();
    const sc = scroller.current;
    if (!doc || !sc || !els?.length) return;
    // The last page that starts above a third of the window.
    const line = sc.scrollTop + sc.clientHeight / 3;
    let lo = 0;
    let hi = els.length - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if (els[mid].offsetTop <= line) lo = mid;
      else hi = mid - 1;
    }
    const end = sc.scrollTop + sc.clientHeight >= sc.scrollHeight - 2;
    const n = end ? els.length : lo + 1;
    at.current = { page: lo + 1, part: (sc.scrollTop + ABOVE - els[lo].offsetTop) / Math.max(1, els[lo].offsetHeight) };
    setPage(n);
    onPage?.(n, doc.numPages);
  };
  const watch = useMemo(() => new PageWatch(), []);
  useEffect(() => {
    if (scroller.current) watch.start(scroller.current);
    return () => watch.stop();
  }, [watch]);
  useEffect(() => {
    let live = true;
    let loaded: PDFDocumentProxy | null = null;
    fetchBytes(src)
      .then(openPdf)
      .then(async (d) => {
        loaded = d;
        if (!live) return void d.loadingTask.destroy();
        // Pages not drawn yet take the first one's shape, so nothing jumps while you scroll.
        const [first, start] = await Promise.all([d.getPage(1).then((p) => p.getViewport({ scale: 1 })).catch(() => null), item != null ? pdfPage(item) : 1]);
        if (!live) return;
        if (first && first.width > 0) setShape(first.height / first.width);
        at.current = { page: Math.min(start, d.numPages), part: 0 };
        setPage(at.current.page);
        setDoc(d);
      })
      .catch(() => live && onError());
    return () => {
      live = false;
      loaded?.loadingTask.destroy();
    };
  }, [src]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    const el = scroller.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setWidth(Math.min(el.clientWidth - 48, 1100)));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  const w = Math.max(200, Math.round(width * zoom));
  // Opened, or drawn at another size (zoom, the window): the same place stays.
  useLayoutEffect(() => {
    if (doc) place();
  }, [doc, w]); // eslint-disable-line react-hooks/exhaustive-deps
  return (
    <>
    <div className="doc-scroll" ref={scroller} onScroll={onScroll}>
      {doc ? (
        <>
          {Array.from({ length: doc.numPages }, (_, i) => <PdfPage key={i} doc={doc} n={i + 1} width={w} watch={watch} shape={shape} />)}
          <div className="doc-note">{doc.numPages} page{doc.numPages > 1 ? 's' : ''}</div>
        </>
      ) : (
        <div className="doc-note"><span className="spinner small" /></div>
      )}
    </div>
    {doc && doc.numPages > 1 && (
      <label className="pdf-go" title="Type a page number and press Enter to go there">
        Page
        <input key={page} autoComplete="off" inputMode="numeric" defaultValue={page} aria-label="Go to page" onFocus={(e) => e.currentTarget.select()}
          onKeyDown={(e) => {
            if (e.key !== 'Enter' && e.key !== 'Escape') return;
            e.preventDefault();
            e.stopPropagation();
            const el = e.currentTarget;
            const n = parseInt(el.value, 10);
            el.value = String(page);
            el.blur();
            if (e.key === 'Enter' && Number.isFinite(n)) goTo(n);
          }} />
        of {doc.numPages}
      </label>
    )}
    </>
  );
}
