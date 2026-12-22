import { beforeEach, afterEach, expect, it, vi } from 'vitest';

const best = { id: 'birefnet', name: 'Best', installed: true, problem: null, zip: 'full.zip' };
const half = { id: 'birefnet-fp16', name: 'Best (half precision)', installed: false, problem: 'Not installed', zip: 'MediaVault-subject-birefnet-fp16-windows.zip' };
let store: Map<string, string>;
let fits: boolean;
/** As after a start of the app. */
const fresh = async () => {
  vi.resetModules();
  const [h, m, a] = await Promise.all([import('./halfsize'), import('./messages'), import('./api')]);
  vi.spyOn(a.api, 'modelsFit').mockImplementation(async () => [{ model: 'birefnet', needMb: 8057, cardMb: 7189, fits }]);
  const models = vi.spyOn(a.api, 'subjectModels').mockResolvedValue([best, half] as never);
  return { ...h, m, models };
};

beforeEach(() => {
  fits = false;
  store = new Map();
  vi.stubGlobal('localStorage', { getItem: (k: string) => store.get(k) ?? null, setItem: (k: string, v: string) => void store.set(k, v) });
});
afterEach(() => vi.unstubAllGlobals());

it('names the file and where to install it, once', async () => {
  const { hintHalfSize, m } = await fresh();
  await hintHalfSize('outline', 'birefnet');
  await hintHalfSize('outline', 'birefnet');
  expect(m.messagesNow()).toHaveLength(1);
  expect(m.messagesNow()[0].text).toContain(half.zip);
  expect(m.messagesNow()[0].text).toContain('Settings → About → Install an update');
  // It went by itself: once more after the next start. Closed by hand: never again.
  m.dismiss(m.messagesNow()[0].id);
  const next = await fresh();
  await next.hintHalfSize('outline', 'birefnet');
  next.m.act(next.m.messagesNow()[0]);
  const last = await fresh();
  await last.hintHalfSize('outline', 'birefnet');
  expect(last.m.messagesNow()).toHaveLength(0);
});

it('says nothing when the model fits, or its twin is there already', async () => {
  fits = true;
  const a = await fresh();
  await a.hintHalfSize('outline', 'birefnet');
  expect(a.models).not.toHaveBeenCalled();
  fits = false;
  a.models.mockResolvedValue([best, { ...half, installed: true, problem: null }] as never);
  await a.hintHalfSize('outline', 'birefnet');
  expect(a.m.messagesNow()).toHaveLength(0);
});
