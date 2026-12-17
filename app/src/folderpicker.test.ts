// The rows of the "Move to…" window for what is typed (components/FolderPicker.tsx).

import { describe, expect, it } from 'vitest';
import type { FolderCard } from './api';
import { pickRows } from './components/FolderPicker';

const f = (id: number, name: string, parent?: FolderCard): FolderCard =>
  ({ id, name, parentId: parent?.id ?? null, path: parent ? [...parent.path, { id: parent.id, name: parent.name }] : [], depth: parent ? parent.depth + 1 : 0 }) as unknown as FolderCard;
const trips = f(1, 'Trips');
const rome = f(2, 'Rome', trips);
const beach = f(3, 'Old beach');
const bea = f(4, 'Bea');
const istanbul = f(5, 'İstanbul', trips);
const all = [trips, rome, istanbul, beach, bea];
const keys = (typed: string, o = {}) => pickRows(all, typed, o).map((r) => r.key);

describe('the rows of the Move window', () => {
  it('nothing typed: the folders used last (those that are still there), then everything', () => {
    expect(keys('', { recent: [4, 99, 2], canMake: true })).toEqual(['r4', 'r2', 'top', '1', '2', '5', '3', '4']);
  });
  it('typed: names that start with it come first, then names with it, then what is inside a match', () => {
    expect(keys('bea')).toEqual(['4', '3']);
    expect(keys('trip')).toEqual(['1', '2', '5']);
    expect(keys('ISTAN')).toEqual(['5']);
    expect(keys('nowhere')).toEqual([]);
  });
  it('the new folder it could be is the last row, unless that one is there already', () => {
    expect(keys('be', { canMake: true })).toEqual(['4', '3', 'new']);
    expect(keys('nowhere', { canMake: true })).toEqual(['new']);
    expect(keys(' BEA ', { canMake: true })).toEqual(['4', '3']);
    // (Another place: "Rome" is only inside Trips.)
    expect(keys('rome', { canMake: true })).toEqual(['2', 'new']);
    expect(keys('rome', { canMake: true, under: 1 })).toEqual(['2']);
  });
});
