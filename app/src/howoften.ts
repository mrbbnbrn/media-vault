// How often a picture or video comes up when the sort is "Random, some more often" (kept as a number: 1 is normal, 0 never).

/** The choices offered; any other number can be typed in the library. */
export const HOW_OFTEN = [0, 0.5, 1, 2, 3, 5, 10];

/** The number as it is shown (duels move it by small steps). */
export const shownWeight = (w: number): number => (w <= 0 ? 0 : Math.max(0.01, Math.round(w * 100) / 100));

export const howOften = (w: number): string => {
  const n = shownWeight(w);
  return n === 0 ? 'never' : n === 1 ? 'as usual' : n === 0.5 ? 'half as often' : n === 2 ? 'twice as often' : `${n}× as often`;
};

/** The same as a sentence: "comes up twice as often", "never comes up" (`many`: "come up …"). */
export const comesUp = (w: number, many = false): string => {
  const c = many ? 'come up' : 'comes up';
  return w <= 0 ? `never ${c}` : `${c} ${howOften(w)}`;
};
/** At the start of a line. */
export const ComesUp = (w: number): string => comesUp(w).replace(/^./, (c) => c.toUpperCase());
