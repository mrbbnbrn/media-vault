import { readFileSync } from 'node:fs';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { dropSwitch, flushSwitches, forgetSwitches, getSwitch, setSwitch, startSwitches, SWITCHES } from './switches';

let old: Map<string, string>;
let file: Record<string, string>;
const keep = async (v: Record<string, string>) => void Object.assign(file, v);

beforeEach(() => {
  old = new Map();
  file = {};
  vi.stubGlobal('localStorage', { getItem: (k: string) => old.get(k) ?? null, setItem: (k: string, v: string) => void old.set(k, v), removeItem: (k: string) => void old.delete(k) });
});
afterEach(() => {
  forgetSwitches();
  vi.unstubAllGlobals();
});

it('takes over what the web engine had, once, and never over something newer', () => {
  old.set('mv.mini', 'old place').set('mv-audio-volume', '0.4').set('mv.todaysPick.D:/Vault', '20000').set('something else', 'x');
  startSwitches({ 'mv.mini': 'new place' }, keep);
  expect([getSwitch('mv.mini'), getSwitch('mv-audio-volume')]).toEqual(['new place', '0.4']);
  flushSwitches();
  // Only what is on the list, and nothing about a vault.
  expect(file).toEqual({ 'mv-audio-volume': '0.4' });
  expect(old.size).toBe(4); // (the build before still finds its own)

  // The next start, now with an engine that keeps nothing.
  const saved = { 'mv.mini': 'new place', ...file };
  forgetSwitches();
  old.clear();
  startSwitches(saved, keep);
  expect([getSwitch('mv.mini'), getSwitch('mv-audio-volume')]).toEqual(['new place', '0.4']);
});

it('what was taken away stays away, whatever the old store says', () => {
  old.set('mv-3d-starts', 'abc 2');
  startSwitches({}, keep);
  dropSwitch('mv-3d-starts');
  expect(getSwitch('mv-3d-starts')).toBeNull();
  forgetSwitches();
  startSwitches(file, keep);
  expect(getSwitch('mv-3d-starts')).toBeNull();
});

it('keeps changes together, and one that could not be written for the next time', async () => {
  const sent: Record<string, string>[] = [];
  let works = false;
  startSwitches({}, async (v) => {
    sent.push(v);
    if (!works) throw new Error('disk full');
  });
  setSwitch('mv.mini', 'a');
  setSwitch('mv.mini', 'b');
  setSwitch('mv-settings-page', 'about');
  expect(sent).toEqual([]);
  flushSwitches();
  await new Promise((r) => setTimeout(r, 0));
  works = true;
  setSwitch('mv-3d-starts', 'abc 1', true);
  expect(sent).toEqual([{ 'mv.mini': 'b', 'mv-settings-page': 'about' }, { 'mv.mini': 'b', 'mv-settings-page': 'about', 'mv-3d-starts': 'abc 1' }]);
});

it('without the app (the preview) nothing changes', () => {
  setSwitch('mv.mini', 'a');
  expect([old.get('mv.mini'), getSwitch('mv.mini')]).toEqual(['a', 'a']);
  dropSwitch('mv.mini');
  expect(old.size).toBe(0);
});

it('the app takes every one of them', () => {
  const rust = readFileSync('src-tauri/src/config.rs', 'utf8');
  const list = rust.slice(rust.indexOf('const REMEMBERED'), rust.indexOf('];', rust.indexOf('const REMEMBERED')));
  expect([...list.matchAll(/"([^"]+)"/g)].map((m) => m[1])).toEqual([...SWITCHES]);
});
