// The background maker of preview clips: what it asks for and in which order.
import { afterEach, expect, it, vi } from 'vitest';
import type { PreviewTask } from './api';
import { mock } from './apimock';

vi.mock('./tinyclip', () => ({ makeVideoPreviews: vi.fn(async () => ({ strip: new Uint8Array([1]), tiny: new Uint8Array([1]) })), makeGifClip: vi.fn(async () => ({ tiny: null })) }));
const { clipVersion, preferPreviews, startPreviewMaker, useMadePreviews } = await import('./previews');
void useMadePreviews;

const task = (id: number, more: Partial<PreviewTask> = {}): PreviewTask => ({ id, kind: 'video', object: `o${id}`, durationMs: 60_000, needStrip: false, needTiny: true, noClip: true, ...more });
const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));
let stop: (() => void) | null = null;
const was = mock.call;
afterEach(() => {
  stop?.();
  mock.call = was;
});

it('makes one at a time, asks again what is on screen after each, and leaves a GIF that does not move alone', async () => {
  let left = [task(1), task(2, { kind: 'gif', durationMs: null }), task(3, { kind: 'gif', durationMs: null })];
  const log: string[] = [];
  let busy = 0;
  mock.call = (async (cmd: string, a: Record<string, unknown>) => {
    if (cmd === 'previews_needed') {
      const first = a.prefer as number[];
      return [...left].sort((x, y) => Number(first.includes(y.id)) - Number(first.includes(x.id)));
    }
    if (cmd !== 'make_previews_with_tool') {
      log.push(cmd);
      return null;
    }
    busy += 1;
    expect(busy).toBe(1);
    await sleep(20);
    busy -= 1;
    log.push(`made ${a.id}`);
    left = left.filter((t) => t.id !== a.id);
    if (a.id === 1) preferPreviews([3], [3]);
    return { strip: false, tiny: a.id !== 3, still: a.id === 3 };
  }) as typeof mock.call;
  stop = startPreviewMaker();
  await vi.waitFor(() => expect(left).toEqual([]), { timeout: 8000 });
  await sleep(30);
  expect(log).toEqual(['made 1', 'made 3', 'made 2']);
  expect([1, 2, 3].map(clipVersion)).toEqual([1, 1, 0]);
});
