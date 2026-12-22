// Settings saved here never go back to what they were by a slow answer.
import { describe, expect, it, vi } from 'vitest';

const server = vi.hoisted(() => ({ release: [] as (() => void)[], got: [] as unknown[] }));
vi.mock('./api', async (real) => ({
  ...(await real<typeof import('./api')>()),
  api: { saveConfig: (c: unknown) => new Promise((r) => {
    server.got.push(c);
    server.release.push(() => r(c));
  }) },
}));

import type { AppConfig } from './api';
import { configIsNewest, configMark, currentConfig, flushSettings, saveAppConfig, setPrefsConfig } from './prefs';

const settle = () => new Promise((r) => setTimeout(r, 0));

describe('the settings and a slow answer', () => {
  it('what was asked for before or during a change is older than it', async () => {
    setPrefsConfig({ facesPaused: true } as AppConfig);
    const before = configMark();
    expect(configIsNewest(before)).toBe(true);
    // Resume, while the app is still reading the old settings for a refresh.
    const saving = saveAppConfig((c) => ({ ...c, facesPaused: false }));
    expect(configIsNewest(before), 'asked before the change').toBe(false);
    const during = configMark();
    expect(configIsNewest(during), 'asked while it was being saved').toBe(false);
    await settle();
    server.release.shift()!();
    await saving;
    expect(configIsNewest(during), 'still: it may have been read before the save').toBe(false);
    const after = configMark();
    expect(configIsNewest(after)).toBe(true);
    expect(currentConfig()!.facesPaused).toBe(false);
  });
});

describe('a slider being dragged', () => {
  const at = () => (currentConfig() as unknown as { n: number }).n;
  const to = (n: number) => saveAppConfig((c) => ({ ...c, n }) as unknown as AppConfig);
  const answer = async () => {
    await settle();
    server.release.splice(0).forEach((f) => f());
  };
  const start = async () => {
    await new Promise((r) => setTimeout(r, 320)); // (the change before is long ago)
    server.got.length = 0;
    setPrefsConfig({ n: 0 } as unknown as AppConfig);
  };

  it('writes the first step at once and the last one when it stops, not each step', async () => {
    await start();
    const all = Array.from({ length: 100 }, (_, i) => to(i + 1));
    expect(at()).toBe(100);
    await answer();
    expect(server.got).toHaveLength(1);
    expect(configMark(), 'not all of it is written yet').toBe(-1);
    await new Promise((r) => setTimeout(r, 350));
    await answer();
    await Promise.all(all);
    expect(server.got).toHaveLength(2);
    expect(server.got[1]).toEqual({ n: 100 });
    expect(configIsNewest(configMark())).toBe(true);
  });

  it('is written at once when it is let go, and by itself when nobody says so', async () => {
    await start();
    void to(1);
    void to(2);
    flushSettings();
    await answer();
    await answer();
    expect(server.got.at(-1)).toEqual({ n: 2 });
    flushSettings();
    expect(server.got).toHaveLength(2);
    // The vault locks or the window goes to the back meanwhile: nothing has to be asked for.
    void to(3);
    await new Promise((r) => setTimeout(r, 350));
    await answer();
    expect(server.got.at(-1)).toEqual({ n: 3 });
  });
});
