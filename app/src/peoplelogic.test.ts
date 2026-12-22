import { describe, expect, it } from 'vitest';
import { matching, groupLabel, peopleInText, photos, ticks, homeOfPeople, nextGroup, whoList } from './peoplelogic';

const folders = [
  { id: 1, name: 'Baran', person: true },
  { id: 2, name: 'Ayşe', person: true },
  { id: 3, name: 'İlknur', person: true },
  { id: 4, name: 'Holiday', person: false },
  { id: 5, name: 'Bora', person: true },
];

describe('people in the search box', () => {
  it('finds two or more people joined by + & , and ve', () => {
    expect(peopleInText('Baran + Ayşe', folders)).toEqual([1, 2]);
    expect(peopleInText('baran & AYŞE', folders)).toEqual([1, 2]);
    expect(peopleInText('Baran, Ayşe, ilknur', folders)).toEqual([1, 2, 3]);
    expect(peopleInText('Baran ve Ayşe', folders)).toEqual([1, 2]);
    expect(peopleInText('Baran and Ayşe', folders)).toEqual([1, 2]);
  });
  it('takes the start of a name when only one person matches', () => {
    expect(peopleInText('bar + ay', folders)).toEqual([1, 2]);
    expect(peopleInText('b + ay', folders)).toBeNull(); // Baran or Bora
  });
  it('ignores single names, ordinary folders and unknown words', () => {
    expect(peopleInText('Baran', folders)).toBeNull();
    expect(peopleInText('Baran + Holiday', folders)).toBeNull();
    expect(peopleInText('Baran + beach', folders)).toBeNull();
    expect(peopleInText('Baran + Baran', folders)).toBeNull();
  });
});

describe('ticks', () => {
  const list = [{ faceId: 1, sure: true }, { faceId: 2, sure: false }, { faceId: 3, sure: true }];
  it('starts from sure = ticked and lets clicks win', () => {
    expect(ticks(list, new Map())).toEqual({ ticked: [1, 3], unticked: [2] });
    expect(ticks(list, new Map([[1, false], [2, true]]))).toEqual({ ticked: [2, 3], unticked: [1] });
    expect(ticks(list, new Map(), true)).toEqual({ ticked: [1, 2, 3], unticked: [] });
  });
});

describe('labels', () => {
  it('reads well', () => {
    expect(groupLabel(0)).toBe('Person 1');
    expect(photos(1)).toBe('1 photo');
    expect(photos(312)).toBe('312 photos');
  });
});

describe('finding a person by name', () => {
  const all = ['Ayşe Yılmaz', 'Ayşe Demir', 'İrem', 'Bob'].map((name) => ({ name }));
  const find = (t: string) => matching(all, t, (x) => x.name).map((x) => x.name);
  it('every word somewhere in the name, Turkish letters and case aside', () => {
    expect(find('')).toHaveLength(4);
    expect(find('  ')).toHaveLength(4);
    expect(find('ayşe')).toEqual(['Ayşe Yılmaz', 'Ayşe Demir']);
    expect(find('yilmaz AYŞE')).toEqual(['Ayşe Yılmaz']);
    expect(find('irem')).toEqual(['İrem']);
    expect(find('zoe')).toEqual([]);
  });
});

describe('naming faces', () => {
  const p = (id: number, name: string, parentId: number | null = null) => ({ id, name, parentId });

  it('offers the very name typed first, then the best guesses, then names that begin like it', () => {
    const all = [p(1, 'Alice'), p(2, 'Ali'), p(3, 'Vali'), p(4, 'Bea')];
    const names = (typed: string, likely: [number, number][] = []) => whoList(all, typed, new Map(likely)).map((x) => x.name);
    expect(names('ali', [[1, 90]])).toEqual(['Ali', 'Alice', 'Vali']);
    expect(names('al', [[3, 50]])).toEqual(['Vali', 'Ali', 'Alice']);
    expect(names('', [[4, 70]])).toEqual(['Bea', 'Ali', 'Alice', 'Vali']);
  });

  it('puts new people where most people are', () => {
    expect(homeOfPeople([])).toBeNull();
    expect(homeOfPeople([p(1, 'a', 9), p(2, 'b', 9), p(3, 'c')])).toBe(9);
    expect(homeOfPeople([p(1, 'a', 9), p(3, 'c')])).toBeNull();
    // People kept inside somebody's folder don't make that the place.
    expect(homeOfPeople([p(1, 'a'), p(2, 'b', 1), p(3, 'c', 1)])).toBeNull();
  });

  it('goes on with the group after the one named, also when the groups were made again', () => {
    const g = (...faceIds: number[]) => ({ faceIds });
    const before = [g(1, 2), g(3), g(4, 5), g(6)];
    expect(nextGroup(before, before[1], [g(1, 2), g(5, 7), g(6)])?.faceIds).toEqual([5, 7]);
    expect(nextGroup(before, before[1], [g(1, 2), g(6)])?.faceIds).toEqual([6]);
    expect(nextGroup(before, before[3], [g(1, 2)])).toBeUndefined();
  });
});
