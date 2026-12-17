import { describe, expect, it } from 'vitest';
import { canMakeViewable, copyName, isPhoneOriginal, typeBadge, viewableText } from './phoneoriginal';

describe('phone originals', () => {
  it('knows which items the window cannot show', () => {
    expect(isPhoneOriginal({ kind: 'image', ext: 'heic' })).toBe(true);
    expect(isPhoneOriginal({ kind: 'image', ext: 'HEIF' })).toBe(true);
    // The window shows AVIF and BMP itself: a placeholder only for those without a thumbnail (from the phone).
    for (const ext of ['avif', 'bmp']) {
      expect(isPhoneOriginal({ kind: 'image', ext, thumb: 'ok' })).toBe(false);
      expect(isPhoneOriginal({ kind: 'image', ext, thumb: null })).toBe(false);
      expect(isPhoneOriginal({ kind: 'image', ext, thumb: 'failed' })).toBe(true);
    }
    expect(isPhoneOriginal({ kind: 'image', ext: 'heic', thumb: 'failed' })).toBe(true);
    expect(isPhoneOriginal({ kind: 'video', ext: 'mov' })).toBe(true);
    expect(isPhoneOriginal({ kind: 'video', ext: 'mkv' })).toBe(true);
    expect(isPhoneOriginal({ kind: 'image', name: 'IMG_1.HEIC' })).toBe(true);
    for (const ext of ['jpg', 'png', 'webp', 'gif'])
      expect(isPhoneOriginal({ kind: 'image', ext })).toBe(false);
    for (const ext of ['mp4', 'm4v', 'webm']) expect(isPhoneOriginal({ kind: 'video', ext })).toBe(false);
    expect(isPhoneOriginal({ kind: 'video', ext: 'heic' })).toBe(false);
    expect(isPhoneOriginal({ kind: 'text', ext: 'ts' })).toBe(false);
  });

  it('offers a viewable copy for those and for plain files of such types', () => {
    expect(canMakeViewable({ kind: 'video', ext: 'mov' })).toBe(true);
    expect(canMakeViewable({ kind: 'image', ext: 'jpg' })).toBe(false);
    for (const ext of ['heic', 'mkv', 'jfif', 'bmp']) expect(canMakeViewable({ kind: 'file', ext })).toBe(true);
    for (const ext of ['docx', 'zip', '']) expect(canMakeViewable({ kind: 'file', ext })).toBe(false);
    expect(canMakeViewable({ kind: 'file', ext: 'ts', size: 4000 })).toBe(false); // program code
    expect(canMakeViewable({ kind: 'file', ext: 'ts', size: 90_000_000 })).toBe(true);
  });

  it('says what was done', () => {
    const none = { copying: 0, shown: 0, already: 0, noTool: false };
    expect(viewableText(none)).toBe('There is nothing to make a viewable copy of.');
    expect(viewableText({ ...none, copying: 1 })).toBe('Making 1 viewable copy next to the original.');
    expect(viewableText({ ...none, copying: 3, shown: 1 })).toBe('1 file is an ordinary picture or video now. Making 3 viewable copies next to the originals.');
    expect(viewableText({ ...none, already: 2 })).toBe('2 already have a viewable copy.');
    expect(viewableText({ ...none, noTool: true })).toContain("isn't installed");
  });

  it('names the badge and the copy', () => {
    expect(typeBadge({ ext: 'heic' })).toBe('HEIC');
    expect(typeBadge({ name: 'a.mov' })).toBe('MOV');
    expect(copyName({ kind: 'image', name: 'IMG_0001.HEIC' })).toBe('IMG_0001.jpg');
    expect(copyName({ kind: 'video', name: 'VID.2024.mov' })).toBe('VID.2024.mp4');
    expect(copyName({ kind: 'image', name: '.heic' })).toBe('Converted.jpg');
  });
});
