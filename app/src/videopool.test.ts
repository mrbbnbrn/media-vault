import { describe, expect, it, vi } from 'vitest';
import { emptyWhenGone, videoInto } from './videopool';

const video = (isConnected: boolean) => ({ isConnected, pause: vi.fn(), removeAttribute: vi.fn(), load: vi.fn() });
const soon = () => new Promise((r) => setTimeout(r, 5));

describe('a video that left the page', () => {
  it('lets go of its file and decoder', async () => {
    const v = video(false);
    emptyWhenGone(v)!();
    await soon();
    expect(v.removeAttribute).toHaveBeenCalledWith('src');
    expect(v.load).toHaveBeenCalledTimes(1);
  });

  it('but not one that is still there (its ref was only set again)', async () => {
    const v = video(true);
    emptyWhenGone(v)!();
    await soon();
    expect(v.removeAttribute).not.toHaveBeenCalled();
  });

  it('the next video keeps the ref when the last one lets go of it', () => {
    const ref: { current: HTMLVideoElement | null } = { current: null };
    const into = videoInto(ref);
    const a = video(false) as unknown as HTMLVideoElement;
    const b = video(true) as unknown as HTMLVideoElement;
    const offA = into(a);
    into(b);
    offA();
    expect(ref.current).toBe(b);
  });
});
