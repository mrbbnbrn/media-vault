import { describe, expect, it } from 'vitest';
import type { TransferDone } from './apitypes';
import { copiesMessage, countdown, doneMessage, failedTitle, formatCode, progressFraction, progressText, waitingText } from './transferlogic';

const done = (p: Partial<TransferDone>): TransferDone => ({ dir: 'receive', done: 0, have: 0, cant: 0, failed: [], stopped: null, folder: null, ...p });

describe('phone transfer words', () => {
  it('formats the pairing code in two groups', () => {
    expect(formatCode('004217')).toBe('004 217');
    expect(formatCode('199921')).toBe('199 921');
    expect(formatCode(' 004 217 ')).toBe('004 217');
    expect(formatCode(null)).toBe('');
    expect(formatCode('12345')).toBe('12345');
  });

  it('counts down the pairing window', () => {
    expect(countdown(120_000, 0)).toBe('2:00');
    expect(countdown(102_000, 0)).toBe('1:42');
    expect(countdown(1_500, 0)).toBe('0:02');
    expect(countdown(0, 5_000)).toBe('0:00');
  });

  it('progress text and fraction', () => {
    const p = { dir: 'send' as const, done: 3, total: 10, bytes: 50, totalBytes: 200, current: 'a.jpg' };
    expect(progressText(p)).toBe('Sending to phone 3/10');
    expect(progressText({ ...p, dir: 'receive', total: 0 })).toBe('Receiving from phone');
    expect(progressFraction(p)).toBe(0.25);
    expect(progressFraction({ ...p, totalBytes: 0 })).toBe(0.3);
    expect(progressFraction({ ...p, totalBytes: 0, total: 0 })).toBeUndefined();
  });

  it('says what arrived', () => {
    expect(doneMessage(done({ done: 12 }), 'Telefon')).toMatchObject({ text: '12 items arrived from Telefon — in Received from phone', kind: 'done' });
    expect(doneMessage(done({ done: 1, have: 2 }), 'Telefon').text).toBe('1 item arrived from Telefon — in Received from phone (2 you already had)');
    expect(doneMessage(done({ done: 0, have: 3 }), null)).toMatchObject({ text: 'Nothing new arrived from your phone (3 you already had)', kind: 'note' });
    const cut = doneMessage(done({ done: 4, stopped: 'Your phone locked its vault.' }), 'Telefon');
    expect(cut.text).toBe('4 items arrived from Telefon — in Received from phone. Stopped: Your phone locked its vault.');
    expect(cut.kind).toBe('problem');
    expect(doneMessage(done({ failed: [['a.heic', 'It is damaged.']] }), 'Telefon'))
      .toMatchObject({ text: 'Nothing new arrived from Telefon (1 failed). “a.heic”: It is damaged.', kind: 'problem' });
  });

  it('several failed files get their own message with a list behind it', () => {
    const d = done({ done: 4, failed: [['a.heic', 'It is damaged.'], ['b.mov', 'The phone couldn’t read it.']] });
    expect(doneMessage(d, 'Telefon')).toMatchObject({ text: '4 items arrived from Telefon — in Received from phone', kind: 'done' });
    expect(failedTitle('receive', 2)).toBe('2 files didn’t arrive');
    expect(failedTitle('send', 2)).toBe('2 files weren’t sent');
  });

  it('a send that broke off carries on by itself: no problem to show', () => {
    const m = doneMessage(done({ dir: 'send', done: 12, stopped: 'The connection to the phone was lost.', waiting: 34 }), 'Telefon');
    expect(m).toEqual({
      text: 'Sent 12 items to Telefon. The connection broke off: 34 are left and go by themselves when the phone is back.',
      kind: 'note',
      short: '12 items sent to your phone, 34 waiting for it',
    });
    expect(doneMessage(done({ dir: 'send', stopped: 'x', waiting: 1 }), null).text)
      .toBe('Nothing was sent to your phone. The connection broke off: 1 is left and goes by itself when the phone is back.');
    expect(waitingText(1)).toMatch(/^1 item waits for your phone and goes as soon as it connects, also after this vault was locked and opened again\. /);
  });

  it('pressing Stop is no problem either', () => {
    expect(doneMessage(done({ done: 3, stopped: 'Stopped on the phone.', cancelled: true }), 'Telefon'))
      .toMatchObject({ text: '3 items arrived from Telefon — in Received from phone. Stopped on the phone.', kind: 'done' });
    expect(doneMessage(done({ dir: 'send', stopped: 'You stopped it.', cancelled: true }), 'Telefon'))
      .toMatchObject({ text: 'Nothing was sent to Telefon. You stopped it.', kind: 'note' });
  });

  it('the notification text never names a file or the phone', () => {
    const secret = /heic|Telefon|geheim/i;
    const cases: Partial<TransferDone>[] = [
      { done: 3, failed: [['geheim.heic', 'geheim.heic is damaged']] },
      { dir: 'send', done: 0, failed: [['geheim.heic', 'x'], ['b.heic', 'y']], stopped: 'Telefon locked' },
      { dir: 'send', done: 2, have: 1, cant: 1, waiting: 5, stopped: 'x' },
    ];
    for (const c of cases) expect(doneMessage(done(c), 'Telefon').short).not.toMatch(secret);
    expect(doneMessage(done({ done: 1200 }), 'Telefon').short).toBe('1,200 items arrived from your phone');
    expect(copiesMessage({ made: 1, failed: [['geheim.heic', 'x']], stopped: false }).short).toBe('1 viewable copy made, 1 failed');
  });

  it('says how the viewable copies went', () => {
    expect(copiesMessage({ made: 3, failed: [], stopped: false })).toEqual({ short: '3 viewable copies made', problem: null });
    expect(copiesMessage({ made: 1, failed: [], stopped: true }).short).toBe('1 viewable copy made, stopped');
    expect(copiesMessage({ made: 0, failed: [['Playable copies', 'No tool.']], stopped: false }).problem).toBe('“Playable copies”: No tool.');
    expect(copiesMessage({ made: 0, failed: [['a', 'x'], ['b', 'x']], stopped: false }).problem).toBe('2 viewable copies couldn’t be made. The originals are kept.');
  });

  it('says what was sent', () => {
    expect(doneMessage(done({ dir: 'send', done: 8, have: 3 }), 'Telefon').text).toBe('Sent 8 items to Telefon (3 it already had)');
    expect(doneMessage(done({ dir: 'send', done: 1 }), 'Telefon').text).toBe('Sent 1 item to Telefon');
    expect(doneMessage(done({ dir: 'send', have: 5 }), 'Telefon')).toMatchObject({ text: 'Telefon already had all 5', kind: 'note' });
    expect(doneMessage(done({ dir: 'send', have: 1 }), null).text).toBe('Your phone already had it');
    expect(doneMessage(done({ dir: 'send', done: 2, cant: 1, have: 1 }), 'Telefon').text).toBe("Sent 2 items to Telefon (1 it already had, 1 it can't take)");
    expect(doneMessage(done({ dir: 'send', cant: 2 }), 'Telefon')).toMatchObject({ text: "Nothing was sent to Telefon (2 it can't take)", kind: 'note' });
  });
});
