// Ctrl+V: something copied outside the app only counts when it came after the last Cut or Copy here.

import { beforeEach, expect, it, vi } from 'vitest';

const clip = { number: 1, content: { files: [] as string[], imagePng: null as number[] | null, ours: false } };
vi.mock('./api', () => ({ winshell: {
  clipboardNumber: vi.fn(async () => clip.number),
  clipboardRead: vi.fn(async () => clip.content),
} }));
const { noteClip, readOutside } = await import('./winclip');
const { forgetVault } = await import('./vaultclosed');

const copyElsewhere = (c: Partial<typeof clip.content>) => {
  clip.number += 1;
  clip.content = { files: [], imagePng: null, ours: false, ...c };
};
beforeEach(() => forgetVault());

it('a screenshot from before a Cut is not pasted, one from after it is', async () => {
  copyElsewhere({ imagePng: [1, 2] });
  expect((await readOutside())?.picture).toHaveLength(2);
  noteClip();
  expect(await readOutside()).toBeNull();
  copyElsewhere({ files: ['D:\\a.jpg'] });
  expect((await readOutside())?.files).toEqual(['D:\\a.jpg']);
});

it('what this app put there, or nothing, is not from outside', async () => {
  copyElsewhere({ ours: true });
  expect(await readOutside()).toBeNull();
  copyElsewhere({});
  expect(await readOutside()).toBeNull();
});

it('a clipboard whose number is not known is looked at as before', async () => {
  copyElsewhere({ files: ['D:\\a.jpg'] });
  clip.number = 0;
  noteClip();
  expect((await readOutside())?.files).toEqual(['D:\\a.jpg']);
});
