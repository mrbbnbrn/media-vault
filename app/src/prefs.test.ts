// Settings saved here never go back to what they were by a slow answer.
import { describe, expect, it, vi } from 'vitest';

const server = vi.hoisted(() => ({ release: [] as (() => void)[] }));
vi.mock('./api', async (real) => ({
  ...(await real<typeof import('./api')>()),
  api: { saveConfig: (c: unknown) => new Promise((r) => server.release.push(() => r(c))) },
}));

import type { AppConfig } from './api';
import { configIsNewest, configMark, currentConfig, saveAppConfig, setPrefsConfig } from './prefs';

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
