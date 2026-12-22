// Naming faces and sorting people into folders: what is sent to the library, in which order, and what undo does.
import { beforeEach, describe, expect, it, vi } from 'vitest';

const said = vi.hoisted(() => ({ log: [] as string[], taken: false, offers: [] as unknown[], failMove: false, goneFolder: 0 }));
vi.mock('../api', async (real) => {
  const note = (name: string, answer: unknown = null) => (...a: unknown[]) => {
    said.log.push(`${name} ${JSON.stringify(a)}`);
    return Promise.resolve(typeof answer === 'function' ? answer(...a) : answer);
  };
  return {
    ...(await real<typeof import('../api')>()),
    api: {
      facesSaid: note('said', (ids: number[]) => ids.map((id) => ({ id }))),
      facesPutBack: note('back'),
      facesReject: note('reject'),
      facesAccept: note('accept', { named: 2, unsure: 1 }),
      facesNewPerson: note('new', () => (said.taken ? Promise.reject(new Error('There is already a folder called “X” here.')) : { folder: 9, accepted: { named: 1, unsure: 0 } })),
      setPersonFolder: note('person'),
      deleteFolder: note('deleteFolder'),
      facesSortAll: note('offers', () => ({ waiting: 0, offers: said.offers })),
      freeCopy: note('copy', (ids: number[]) => ids.map((i) => i + 100)),
      folders: note('folders', () => []),
      moveItems: note('move', (_: number[], to: number | null) => (said.failMove || (to != null && to === said.goneFolder) ? Promise.reject(new Error('no')) : 1)),
      deleteItems: note('delete'),
      deleteForever: note('forever'),
    },
  };
});

import { clearUndo, peekUndo, pushUndo, redoLast, undoLast } from '../undo';
import { folderCalled, newPerson, folderAsPerson } from './FaceBoxes';
import { placeInFolder } from './FaceSort';

beforeEach(() => {
  Object.assign(said, { log: [], taken: false, offers: [], failMove: false, goneFolder: 0 });
  clearUndo();
});

describe('a new person', () => {
  it('whose name is taken changes nothing: the old name stays on the face', async () => {
    said.taken = true;
    await expect(newPerson('X', [4])).rejects.toThrow('already a folder');
    expect(said.log.map((l) => l.split(' ')[0])).toEqual(['said', 'new']);
    expect(peekUndo()).toBeFalsy();
  });

  it('from a group: the unticked faces are not them, and undo puts all of it back', async () => {
    await newPerson('X', [4, 5], { faceIds: [4, 5], what: '2 faces', not: [6], seen: [5] });
    expect(said.log).toEqual(['said [[4,5,6]]', 'new ["X",null,[4,5],true,[5]]', 'reject [[6],9]']);
    await undoLast();
    expect(said.log.slice(3)).toEqual(['back [[{"id":4},{"id":5},{"id":6}]]', 'deleteFolder [9]']);
  });

  it('can be the folder that is there', async () => {
    const f = { id: 3, name: 'Ali', person: false };
    expect(await folderAsPerson(f, [4])).toEqual({ named: 2, unsure: 1 });
    expect(said.log).toEqual(['said [[4]]', 'person [3,true]', 'accept [[4],3,null]']);
    await undoLast();
    expect(said.log.at(-1)).toBe('person [3,false]');
    const list = [{ name: 'ali', parentId: 5 }, { name: 'Ali ', parentId: null }, { name: 'Çınar', parentId: null }];
    expect(folderCalled(list, 'ALI')).toBe(list[1]);
    expect(folderCalled(list, 'çınar')).toBeUndefined();
  });
});

describe('sorting into a person’s folder', () => {
  const photo = (id: number, folderId: number | null) => ({ id, folderId, name: `${id}.jpg` });

  it('moves what is free, copies what is in somebody else’s folder, and undoes both as one', async () => {
    said.offers = [{ folder: 7, name: 'Ali', items: [photo(1, null), photo(2, 8)], elsewhere: [[2, 'Baran']] }];
    await placeInFolder([1, 2, 3], 7, 'Ali', 'move', pushUndo);
    expect(said.log).toEqual(['offers [{"ids":[1,2,3]}]', 'copy [[2],7]', 'move [[1],7]']);
    said.log = [];
    await undoLast();
    expect(said.log).toEqual(['move [[1],null]', 'delete [[102]]', 'forever [[102]]']);
    expect(await redoLast()).toMatchObject({ done: false });
  });

  it('undone when an old folder is gone: the rest goes back, and it is said', async () => {
    said.offers = [{ folder: 7, name: 'Ali', items: [photo(1, 5), photo(3, 6), photo(2, 8)], elsewhere: [[2, 'Baran']] }];
    await placeInFolder([1, 2, 3], 7, 'Ali', 'move', pushUndo);
    said.log = [];
    said.goneFolder = 5;
    expect(await undoLast()).toContain('1 item stays where it is');
    expect(said.log.filter((l) => !l.startsWith('folders'))).toEqual(['move [[1],5]', 'move [[3],6]', 'delete [[102]]', 'forever [[102]]']);
  });

  it('goes by how things are now, not by an old list', async () => {
    said.offers = [];
    await placeInFolder([1], 7, 'Ali', 'copy', pushUndo);
    expect(said.log).toEqual(['offers [{"ids":[1]}]']);
    expect(peekUndo()).toBeFalsy();
    // It was moved to folder 5 since the list was made: undo takes it back there.
    said.offers = [{ folder: 7, name: 'Ali', items: [photo(1, 5)], elsewhere: [] }];
    await placeInFolder([1], 7, 'Ali', 'move', pushUndo);
    await undoLast();
    expect(said.log.at(-1)).toBe('move [[1],5]');
  });

  it('a move that fails leaves the copies undoable', async () => {
    said.offers = [{ folder: 7, name: 'Ali', items: [photo(1, null), photo(2, 8)], elsewhere: [[2, 'Baran']] }];
    said.failMove = true;
    await expect(placeInFolder([1, 2], 7, 'Ali', 'move', pushUndo)).rejects.toThrow();
    await undoLast();
    expect(said.log.slice(-2)).toEqual(['delete [[102]]', 'forever [[102]]']);
  });
});
