import { renderToStaticMarkup } from 'react-dom/server';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { api, type SecondCopy, type SecondDone, type SecondOffer, type SecondQuestion, type SecondStatus } from '../api';
import { mock, mockEmit } from '../apimock';
import { clearJobs, jobList, listenForJobs } from '../jobs';
import { longJobs } from '../keepopen';
import { act, dismiss, messagesNow } from '../messages';
import { ago, buttonFor, headline, isLate, listenForSecondCopy, roughTime, runningText } from '../secondcopy';
import { setSettingsOpener } from '../settingslink';
import { startCheck, tasksNow } from '../tasks';
import { CopyCard, OfferCard } from './SecondCopy';

const longWork = () => longJobs().map((j) => j.label);
const DAY = 86_400_000;
const now = 1_900_000_000_000;
const copy = (over: Partial<SecondCopy> = {}): SecondCopy => ({
  path: 'E:\\V - second copy', here: true, when: 'day', remindDays: 14, updatedAt: now - DAY, items: 10, bytes: 2e9, checkedAt: null, check: '', checkOk: true,
  oldPassword: false, repairable: 0, lost: 0, ask: null, full: false, trouble: null, ...over,
});
const question = (over: Partial<SecondQuestion> = {}): SecondQuestion => ({
  id: 'q', text: 'x', yes: 'Make the copy like the vault', copyAt: now - DAY, vaultAt: now - 30 * DAY, copyItems: 30, vaultItems: 1005, onlyCopy: 25, onlyVault: 1000, left: false, ...over,
});
const status = (c: SecondCopy, running: SecondStatus['running'] = null): SecondStatus => ({ notPossible: null, copy: c, running });
const offer = (over: Partial<SecondOffer> = {}): SecondOffer => ({
  path: 'E:\\V - second copy', again: false, bytes: 8e9, free: 9e11, seconds: 1500, refused: null, ...over,
});
const done = (over: Partial<SecondDone> = {}): SecondDone => ({ text: null, error: false, button: null, repaired: [], ...over });

describe('what the page says about the second copy', () => {
  it('tells how long ago in whole days, like the reminder counts them', () => {
    expect(ago(now - 30_000, now)).toBe('1 minute ago');
    expect(ago(now - 3 * 3_600_000, now)).toBe('3 hours ago');
    expect(ago(now - 1.6 * DAY, now)).toBe('yesterday');
    expect(ago(now - 12.9 * DAY, now)).toBe('12 days ago');
    expect(ago(now + DAY, now)).toBe('just now');
  });

  it('is late after the days you chose, never when you chose never', () => {
    expect(isLate(copy({ updatedAt: now - 13.9 * DAY }), now)).toBe(false);
    expect(isLate(copy({ updatedAt: now - 14 * DAY }), now)).toBe(true);
    expect(isLate(copy({ updatedAt: now - 400 * DAY, remindDays: 0 }), now)).toBe(false);
    expect(isLate(copy({ updatedAt: null }), now)).toBe(false);
  });

  it('puts what matters most first', () => {
    expect(headline(status(copy()), now)).toEqual({ text: 'All is well.', tone: 'good' });
    expect(headline(status(copy({ ask: question(), updatedAt: now - 90 * DAY })), now).text).toContain('question');
    expect(headline(status(copy({ ask: question({ left: true }) })), now).tone).toBe('info');
    expect(headline(status(copy({ updatedAt: null })), now).tone).toBe('bad');
    expect(headline(status(copy({ updatedAt: null }), { what: 'update', byHand: true, done: 0, total: 0 }), now).text).toContain('being made');
    expect(headline(status(copy({ checkOk: false })), now).text).toContain('damage');
    expect(headline(status(copy({ lost: 2 })), now)).toMatchObject({ tone: 'bad', text: expect.stringContaining('2 files are damaged in the vault') });
    expect(headline(status(copy({ updatedAt: now - 20 * DAY, here: false })), now).text).toBe('The last update was 20 days ago. Connect its drive for a new one.');
  });

  it('gives rough times and sizes', () => {
    expect(roughTime(20)).toBe('about a minute');
    expect(roughTime(6 * 60)).toBe('about 6 minutes');
    expect(roughTime(27 * 60)).toBe('about 25 minutes');
    expect(roughTime(60 * 60)).toBe('about an hour');
    expect(roughTime(5.4 * 3600)).toBe('about 5.5 hours');
    expect(runningText({ what: 'check', byHand: true, done: 0, total: 0 })).toBe('Checking…');
    expect(runningText({ what: 'repair', byHand: true, done: 1, total: 3 })).toBe('Repairing… 1 of 3');
    expect(runningText({ what: 'update', byHand: true, done: 1e9, total: 2e9 })).toMatch(/^Updating… 1.* of 2/);
  });
});

describe('the offer for a folder', () => {
  const html = (o: SecondOffer) => renderToStaticMarkup(<OfferCard offer={o} onYes={() => {}} onOther={() => {}} />);
  it('says what it takes before anything is made', () => {
    const h = html(offer());
    expect(h).toContain('about 25 minutes');
    expect(h).toContain('Make the second copy');
  });
  it('offers no way on when the folder will not do', () => {
    const h = html(offer({ refused: 'inside the vault' }));
    expect(h).toContain('inside the vault');
    expect(h).not.toContain('Make the second copy');
    expect(h).toContain('Another folder');
  });
  it('knows a copy that is there already', () => {
    expect(html(offer({ again: true, seconds: null }))).toContain('Only what is new or changed');
  });
});

describe('the card of a second copy', () => {
  const html = (c: SecondCopy, running: SecondStatus['running'] = null) => renderToStaticMarkup(<CopyCard status={status(c, running)} copy={c} run={async () => {}} />);
  const off = (h: string, label: string) => new RegExp(`<button[^>]*disabled=""[^>]*>(?:<svg.*?</svg>)?\\s*${label}`).test(h);
  it('can do nothing while its drive is away, and stops what runs', () => {
    expect(off(html(copy()), 'Update now')).toBe(false);
    const away = html(copy({ here: false, repairable: 2 }));
    expect(off(away, 'Update now') && off(away, 'Repair')).toBe(true);
    const busy = html(copy(), { what: 'update', byHand: false, done: 1, total: 2 });
    expect(off(busy, 'Update now')).toBe(true);
    expect(busy).toContain('>Stop<');
  });
  it('shows the question with its own button, and the old password', () => {
    const h = html(copy({ ask: question({ text: '25 of 30 files are gone.' }), oldPassword: true }));
    expect(h).toContain('25 of 30 files are gone.');
    expect(h).toContain('30 files (25 only there), last updated');
    expect(h).toMatch(/1.?005 files \(1.000 only there\), last saved/);
    for (const b of ['Make the copy like the vault', 'Leave the copy as it is', 'Bring them into the vault']) expect(h).toContain(b);
    expect(html(copy({ ask: question({ onlyCopy: 0, left: true }) }))).not.toMatch(/Bring them|Leave the copy/);
    expect(h).not.toContain('Start the copy over');
    expect(html(copy({ full: true }))).toContain('Start the copy over');
    expect(h).toContain('still opens with the old one');
  });
});

describe('while it works', () => {
  beforeEach(() => {
    listenForJobs();
    listenForSecondCopy();
  });
  afterEach(() => {
    clearJobs();
    messagesNow().forEach((m) => dismiss(m.id));
    vi.restoreAllMocks();
  });

  it('is one job in the ring, by bytes, that can be stopped', async () => {
    const stop = vi.spyOn(api, 'cancelTask').mockResolvedValue();
    mockEmit('second-progress', { what: 'update', byHand: true, done: 0, total: 0 });
    mockEmit('second-progress', { what: 'update', byHand: true, done: 5e8, total: 2e9 });
    const j = jobList().filter((x) => x.id === 'second');
    expect(j).toHaveLength(1);
    expect(j[0]).toMatchObject({ done: 500, total: 2000, unit: 'MB', fraction: 0.25, long: true });
    expect(longWork()).toEqual(['Updating the second copy']);
    j[0].cancel!();
    expect(stop).toHaveBeenCalledWith('second');
    mockEmit('second-done', done({ text: 'The second copy is up to date.' }));
    expect(jobList().find((x) => x.id === 'second')!.endedAt).toBeTruthy();
    expect(messagesNow()[0]).toMatchObject({ text: 'The second copy is up to date.', kind: 'done' });
  });

  it('never comes back when its last word arrives after locking', () => {
    mockEmit('second-progress', { what: 'update', run: 7, byHand: true, done: 0, total: 9 });
    clearJobs();
    mockEmit('second-progress', { what: 'update', run: 7, byHand: true, done: 8, total: 9 });
    expect(jobList()).toEqual([]);
    expect(longWork()).toEqual([]);
    mockEmit('second-progress', { what: 'update', run: 8, byHand: true, done: 0, total: 9 });
    expect(longWork(), 'the next one is shown').toHaveLength(1);
  });

  it('is quiet by itself, and says nothing when all went well', () => {
    mockEmit('second-progress', { what: 'update', byHand: false, done: 0, total: 9 });
    expect(jobList()).toMatchObject([{ id: 'second-auto', quiet: true, long: false }]);
    expect(longWork(), 'it does not keep the vault from locking').toEqual([]);
    mockEmit('second-done', done());
    expect(jobList()[0].endedAt).toBeTruthy();
    expect(messagesNow()).toHaveLength(0);
  });

  it('offers what helps', () => {
    const update = vi.spyOn(api, 'secondUpdate').mockResolvedValue();
    const repair = vi.spyOn(api, 'secondRepair').mockResolvedValue();
    const opened = vi.fn();
    setSettingsOpener(opened);
    mockEmit('second-done', done({ text: 'The second copy was last updated 16 days ago.', button: 'update' }));
    act(messagesNow()[0]);
    expect(update).toHaveBeenCalledWith();
    buttonFor(done({ button: 'repair' }))!.run();
    expect(repair).toHaveBeenCalledWith(null);
    buttonFor(done({ button: 'open' }))!.run();
    expect(opened).toHaveBeenCalledWith('second', undefined);
    expect(buttonFor(done())).toBeUndefined();
  });

  it('takes repaired files off the damage report, so they are not offered for the trash', async () => {
    vi.spyOn(api, 'checkDamage').mockResolvedValue();
    await startCheck();
    const item = (id: number) => ({ id, name: `${id}.jpg`, location: 'Top level', inTrash: false, problem: 'damaged' });
    mockEmit('check-done', { Ok: { itemsChecked: 3, bytesChecked: 1, damaged: [item(1), item(2)], thumbsRedone: 0, madeRedone: 0, backupsOk: 1, backupsBad: [], vaultFilesFixed: 0, drive: null, cancelled: false, seconds: 1 } });
    const listed = () => {
      const r = tasksNow().checkResult;
      return r && 'report' in r ? r.report.damaged.map((d) => d.id) : [];
    };
    expect(listed()).toEqual([1, 2]);
    mockEmit('second-done', done({ text: '1 file is good again.', repaired: [1] }));
    expect(listed()).toEqual([2]);
  });
});

describe('opening a second copy in the preview', () => {
  it('is refused unless it is to be a vault of its own', async () => {
    const path = 'E:\\Photos - second copy';
    await expect(mock.call('unlock', { path, password: 'password' })).rejects.toThrow('second copy');
    await expect(mock.call('unlock', { path, password: 'password', takeOver: true })).resolves.toMatchObject({ path });
    await expect(mock.call('unlock', { path, password: 'password' })).resolves.toMatchObject({ path });
  });
});
