// Read-only views for text and PDF files (decrypted in memory only).

import { useEffect, useMemo, useRef, useState } from 'react';
import type { PDFDocumentProxy } from 'pdfjs-dist';
import { decodeText, drawPage, fetchBytes, forgetPage, openPdf } from '../docs';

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

export function PdfView({ src, zoom, onError }: { src: string; zoom: number; onError: () => void }) {
  const [doc, setDoc] = useState<PDFDocumentProxy | null>(null);
  const [width, setWidth] = useState(800);
  const [shape, setShape] = useState(1.3);
  const scroller = useRef<HTMLDivElement>(null);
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
        const first = await d.getPage(1).then((p) => p.getViewport({ scale: 1 })).catch(() => null);
        if (!live) return;
        if (first && first.width > 0) setShape(first.height / first.width);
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
  return (
    <div className="doc-scroll" ref={scroller}>
      {doc ? (
        <>
          {Array.from({ length: doc.numPages }, (_, i) => <PdfPage key={i} doc={doc} n={i + 1} width={w} watch={watch} shape={shape} />)}
          <div className="doc-note">{doc.numPages} page{doc.numPages > 1 ? 's' : ''}</div>
        </>
      ) : (
        <div className="doc-note"><span className="spinner small" /></div>
      )}
    </div>
  );
}
