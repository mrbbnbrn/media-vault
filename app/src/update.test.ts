import { beforeEach, describe, expect, it, vi } from 'vitest';
import { api, type UpdateInfo, type UpdateStatus } from './api';
import { jobList } from './jobs';
import { mockListeners } from './mockbus';
import { installUpdate, previousWords, tellUpdateNews, updateWords } from './update';

const said: [string, string][] = [];
vi.mock('./messages', () => ({ say: (t: string, k: string) => said.push([t, k]) }));

const info = (p: Partial<UpdateInfo>): UpdateInfo => ({
  file: 'MediaVault-app-windows.zip', what: ['Media Vault'], app: true, build: 118, current: 117, step: 'newer', oldLibrary: false, bytes: 3e7, ...p,
});

beforeEach(() => void (said.length = 0));

describe('what the question says', () => {
  it('names both builds, and asks with care for an older one', () => {
    expect(updateWords(info({})).lead).toBe('This is build 118 (you have 117).');
    expect(updateWords(info({ build: 117, step: 'same' })).lead).toContain('the one you have');
    const older = updateWords(info({ build: 116, step: 'older', oldLibrary: true }));
    expect(older).toMatchObject({ lead: 'This is build 116, older than yours (117).', careful: true });
    expect(older.warn).toContain('Build 116 can’t open vaults');
    expect(older.warn).toContain('could remove files');
    expect(updateWords(info({ build: null, step: 'older' })).lead).toContain('older version than yours (build 117)');
    expect(updateWords(info({ build: 118, current: null, step: 'unknown' })).lead).toBe('This is build 118.');
    expect(updateWords(info({ build: 118, oldLibrary: true })).warn).toBeNull();
  });

  it('lists the parts', () => {
    const w = updateWords(info({ app: false, step: 'parts', build: null, what: ['Face recognition', 'AI upscaler'] }));
    expect(w.lead).toBe('In this zip: Face recognition, AI upscaler.');
    expect(updateWords(info({ what: ['Media Vault', 'Web engine 143'] })).lead).toContain('It also brings: Web engine 143.');
  });

  it('offers the version before, or the newer one again after going back', () => {
    const s = (build: number | null, previous: UpdateStatus['previous']): UpdateStatus => ({ build, previous, runsPrevious: false });
    expect(previousWords(s(118, null))).toBeNull();
    expect(previousWords(s(118, { build: 117, oldLibrary: true }))).toMatchObject({ title: 'Go back to build 117', button: 'Go back…' });
    expect(previousWords(s(118, { build: 117, oldLibrary: true }))!.warn).toContain('README.txt');
    expect(previousWords(s(118, { build: 117, oldLibrary: false }))!.warn).toBeNull();
    expect(previousWords(s(118, { build: null, oldLibrary: true }))!.warn).toContain('could remove files');
    expect(previousWords(s(117, { build: 118, oldLibrary: false }))).toMatchObject({ title: 'Go to build 118 again', warn: null });
    expect(previousWords(s(118, { build: null, oldLibrary: true }))!.title).toBe('Go back to the version before');
    // Opened as "MediaVault (previous).exe" because the new one didn't open.
    expect(previousWords({ build: 117, previous: { build: 117, oldLibrary: false }, runsPrevious: true })!.title).toBe('Use this version from now on');
  });
});

describe('installing', () => {
  it('shows progress in the ring; a failure says why and can be tried again', async () => {
    let fraction: number | undefined;
    const run = vi.spyOn(api, 'updateInstall').mockImplementationOnce(async () => {
      mockListeners.get('update-progress')?.forEach((f) => f({ done: 5e6, total: 2e7 }));
      fraction = jobList().find((j) => j.id === 'update')?.fraction;
      throw new Error('There is no room.');
    }).mockRejectedValueOnce(new Error('Stopped.')).mockResolvedValueOnce();
    await installUpdate('a.zip');
    expect(fraction).toBe(0.25);
    expect(said).toEqual([['There is no room.', 'problem']]);
    await installUpdate('a.zip');
    expect(said[1]).toEqual(['Stopped. Nothing was installed.', 'note']);
    // It works: the app is closing, nothing can be started any more.
    await installUpdate('a.zip');
    await installUpdate('a.zip');
    expect(run).toHaveBeenCalledTimes(3);
    expect(mockListeners.get('update-progress')?.size).toBe(0);
  });

  it('says once after the start what became of it', async () => {
    vi.spyOn(api, 'updateNews').mockResolvedValueOnce({ ok: false, text: 'Not installed.' });
    tellUpdateNews();
    await Promise.resolve().then(() => {});
    expect(said).toEqual([['Not installed.', 'problem']]);
  });
});
