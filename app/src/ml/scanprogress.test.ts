import { describe, expect, it } from 'vitest';
import type { FaceScan, FaceScanDone } from '../api';
import { askedText, doneText, scanLine, scanPlace, scanRow, stoppedText, thumbsLeft } from './scanprogress';

const n = (x: number) => x.toLocaleString();
const scan = (p: Partial<FaceScan> = {}): FaceScan => ({
  waiting: 5000, asked: 0, askedLeft: 0, folders: [], singleItems: false, done: 0, faces: 0, failed: 0, secondsLeft: null, hold: null, device: null, problem: null, ...p,
});
const names = (id: number) => (id === 7 ? 'Holiday' : undefined);

describe('the face scan in words', () => {
  it('what you asked for is counted on its own, by the folder’s name', () => {
    const s = scan({ asked: 1240, askedLeft: 928, folders: [7], done: 312, faces: 48, secondsLeft: 130, device: 'gpu' });
    const r = scanRow(s, names);
    expect([r.label, r.done, r.total, r.held]).toEqual(['Scanning faces in “Holiday”', 312, 1240, null]);
    expect(scanLine(s, names)).toBe(`Scanning faces in “Holiday” · 312 of ${n(1240)} · 48 faces · graphics card · about 2 min left`);
  });

  it('nothing asked for (or all of it done): everything waiting counts', () => {
    const r = scanRow(scan({ asked: 40, askedLeft: 0, folders: [7], done: 40, waiting: 160 }), names);
    expect([r.label, r.done, r.total]).toEqual(['Scanning faces', 40, 200]);
  });

  it('says why it waits, and never a time then', () => {
    const line = (p: Partial<FaceScan>) => scanLine(scan({ waiting: 928, secondsLeft: 60, ...p }), names);
    expect(line({ hold: 'paused' })).toBe('Face scan paused · 928 left');
    expect(line({ hold: 'pausedAll' })).toBe('Face scan waits: background work is paused · 928 left');
    expect(line({ hold: 'away' })).toBe("Face scan starts when you're away · 928 waiting");
    expect(line({ problem: 'The runtime is missing.', hold: 'paused' })).toBe('Face scan stopped: The runtime is missing.');
    // Going on, only slower.
    expect(line({ hold: 'video', done: 72 })).toContain('slower while a video plays');
    expect(scanRow(scan({ hold: 'hands' }), names).held).toBeNull();
    expect(line({ hold: 'card', done: 72 })).toContain('slower while 3D or an upscale uses the graphics card · about');
  });

  it('names the place only when there is one to name', () => {
    expect(scanPlace({ folders: [7], singleItems: false }, names)).toBe('“Holiday”');
    expect(scanPlace({ folders: [8], singleItems: false }, names)).toBe('the folder you chose');
    expect(scanPlace({ folders: [7, 8], singleItems: false }, names)).toBe('2 folders');
    expect(scanPlace({ folders: [7], singleItems: true }, names)).toBe('the items you chose');
    expect(scanPlace({ folders: [], singleItems: false }, names)).toBe('');
  });

  it('when it is done: what was read, found and not readable', () => {
    const d: FaceScanDone = { asked: true, folders: [7], singleItems: false, items: 1240, faces: 210, failed: 3, seconds: 90, device: 'gpu', waiting: 0 };
    expect(doneText(d)).toBe(`Faces scanned: ${n(1237)} items, 210 faces. 3 couldn't be read.`);
    expect(doneText({ ...d, items: 1, faces: 1, failed: 0 }, '“Holiday”')).toBe('Faces scanned in “Holiday”: 1 item, 1 face.');
  });

  it('after asking and after stopping', () => {
    expect(askedText(1240, '“X”', false)).toBe(`Scanning ${n(1240)} items in “X” for faces.`);
    expect(askedText(1, '“X”', true)).toBe('Scanning 1 item in “X” for faces. (Face scanning was paused; it is on again.)');
    expect(askedText(0, '“X”', true)).toBe('Everything in “X” has been scanned for faces already.');
    expect(stoppedText(928)).toContain('928 items not scanned');
    expect(stoppedText(0)).toBe('Face scan stopped.');
  });

  it('the thumbnail job counts only what needs no faces', () => {
    expect(thumbsLeft({ left: 900, facesLeft: 860 })).toBe(40);
    expect(thumbsLeft({ left: 10, facesLeft: 12 })).toBe(0);
  });

  it('nothing to scan is not called scanned where face search may be off', () => {
    expect(askedText(0, '“X”', false)).toContain('has been scanned');
    expect(askedText(0, '“X”', false, true)).toMatch(/^Nothing to scan in “X”: .*face search is off/);
    expect(askedText(3, '“X”', false, true)).toContain('Scanning 3 items');
  });
});
