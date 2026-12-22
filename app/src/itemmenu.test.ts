import { beforeEach, describe, expect, it, vi } from 'vitest';

const api = { freeCopiesOf: vi.fn(), deleteItems: vi.fn(), restoreItems: vi.fn(async () => ({ there: 1, homeless: 0 })) };
const changed = vi.fn();
vi.mock('./api', () => ({ api }));
vi.mock('./media', () => ({ noteItemsChanged: changed, kickThumbnails: vi.fn() }));

const { setItemTrasher, trashFromViewer } = await import('./itemmenu');
const { savedNextTo } = await import('./vieweractions');
const { clearUndo, peekUndo, undoLast } = await import('./undo');

beforeEach(() => {
  vi.resetAllMocks();
  clearUndo();
  setItemTrasher(null);
  api.freeCopiesOf.mockResolvedValue([]);
  api.deleteItems.mockResolvedValue(1);
});

describe('Delete in the viewer', () => {
  it('without the library (multi-screen): moves it to the trash, once, and Ctrl+Z brings it back', async () => {
    const going = vi.fn();
    expect(await trashFromViewer(7, going)).toBe(true);
    expect(api.deleteItems).toHaveBeenCalledExactlyOnceWith([7]);
    expect(going).toHaveBeenCalledTimes(1);
    await undoLast();
    expect(api.restoreItems).toHaveBeenCalledWith([7]);
    expect(peekUndo()).toBeNull();
  });

  it('an original with copies that take no space stays (the library asks what to do with them)', async () => {
    api.freeCopiesOf.mockResolvedValue([[7, [{ id: 8 }]]]);
    const going = vi.fn();
    await expect(trashFromViewer(7, going)).rejects.toThrow(/copies that take no space/);
    expect(going).not.toHaveBeenCalled();
    expect(api.deleteItems).not.toHaveBeenCalled();
  });

  it('not being able to look for copies keeps it too', async () => {
    api.freeCopiesOf.mockRejectedValue(new Error('busy'));
    await expect(trashFromViewer(7)).rejects.toThrow('busy');
    expect(api.deleteItems).not.toHaveBeenCalled();
  });

  it('a delete that failed is passed on, and leaves nothing to undo', async () => {
    api.deleteItems.mockRejectedValue(new Error('locked'));
    await expect(trashFromViewer(7)).rejects.toThrow('locked');
    expect(peekUndo()).toBeNull();
    setItemTrasher(async () => {
      throw new Error('the drive is full');
    });
    await expect(trashFromViewer(7)).rejects.toThrow('the drive is full');
  });
});

describe('something saved next to an item', () => {
  it('the folder loads again, and Ctrl+Z takes it away', async () => {
    savedNextTo([5, 6], '2 frames');
    expect(changed).toHaveBeenCalledTimes(1);
    expect(peekUndo()?.label).toBe('Saved 2 frames');
    await undoLast();
    expect(api.deleteItems).toHaveBeenCalledWith([5, 6]);
    expect(changed).toHaveBeenCalledTimes(2);
  });

  it('one that was there already is not taken away by an undo', () => {
    savedNextTo([], 'x');
    expect(peekUndo()).toBeNull();
  });
});
