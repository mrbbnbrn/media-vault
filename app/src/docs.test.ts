import { describe, expect, it, vi } from 'vitest';
import { decodeText, TEXT_LIMIT, drawPage, MAX_PAGE_PIXELS, pageScale } from './docs';

const enc = (s: string) => new TextEncoder().encode(s);

describe('text decoding', () => {
  it('reads UTF-8, with or without a BOM', () => {
    expect(decodeText(enc('Merhaba dünya, şöyle')).text).toBe('Merhaba dünya, şöyle');
    expect(decodeText(new Uint8Array([0xef, 0xbb, 0xbf, ...enc('ğüş')])).text).toBe('ğüş');
  });

  it('reads UTF-16 with a BOM', () => {
    const s = 'İstanbul';
    const b = new Uint8Array(2 + s.length * 2);
    b[0] = 0xff;
    b[1] = 0xfe;
    for (let i = 0; i < s.length; i++) {
      b[2 + i * 2] = s.charCodeAt(i) & 0xff;
      b[3 + i * 2] = s.charCodeAt(i) >> 8;
    }
    expect(decodeText(b)).toMatchObject({ text: 'İstanbul', encoding: 'UTF-16' });
  });

  it('falls back to the Turkish Windows code page for old files', () => {
    // "Çağrı" in Windows-1254: C7 61 F0 72 FD
    const r = decodeText(new Uint8Array([0xc7, 0x61, 0xf0, 0x72, 0xfd]));
    expect(r).toMatchObject({ text: 'Çağrı', encoding: 'Windows-1254' });
  });

  it('shows the beginning of very large files without breaking a character', () => {
    const big = new Uint8Array(TEXT_LIMIT + 10).fill(0x61);
    big.set(enc('ş'), TEXT_LIMIT - 1); // 2-byte character cut in half by the limit
    const r = decodeText(big);
    expect(r.truncated).toBe(true);
    expect(r.encoding).toBe('UTF-8');
    expect(r.text.length).toBe(TEXT_LIMIT - 1);
  });
});

describe('drawing PDF pages', () => {
  const a4 = { width: 595, height: 842 };

  it('sharp at the screen\'s own pixels', () => {
    expect(pageScale(a4, 1190, 1)).toBe(2);
    expect(pageScale(a4, 1190, 1.5)).toBe(3);
  });

  it('never more than 16 million pixels, however far you zoom in', () => {
    const k = pageScale(a4, 6600, 1.5);
    expect(a4.width * k * a4.height * k).toBeLessThanOrEqual(MAX_PAGE_PIXELS * 1.001);
    expect(a4.width * k * a4.height * k).toBeGreaterThan(MAX_PAGE_PIXELS * 0.99);
  });

  it('a page no longer wanted is stopped, and that is not an error', async () => {
    let fail: (e: Error) => void = () => {};
    const cancel = vi.fn(() => fail(new Error('cancelled')));
    const page = { getViewport: ({ scale }: { scale: number }) => ({ width: 100 * scale, height: 200 * scale }), render: () => ({ promise: new Promise((_, no) => { fail = no; }), cancel }) };
    const doc = { getPage: async () => page } as unknown as Parameters<typeof drawPage>[0];
    vi.stubGlobal('window', { devicePixelRatio: 1 });
    const canvas = { width: 0, height: 0, style: {} } as unknown as HTMLCanvasElement;
    const job = drawPage(doc, 1, canvas, 300);
    await new Promise((r) => setTimeout(r, 0));
    expect([canvas.width, canvas.height]).toEqual([300, 600]);
    job.cancel();
    await job.done;
    expect(cancel).toHaveBeenCalledTimes(1);
    // Stopped before it began: nothing is drawn at all.
    const c2 = { width: 1, height: 1, style: {} } as unknown as HTMLCanvasElement;
    const j2 = drawPage(doc, 1, c2, 300);
    j2.cancel();
    await j2.done;
    expect(c2.width).toBe(1);
    vi.unstubAllGlobals();
  });
});
