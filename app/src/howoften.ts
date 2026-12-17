// How often a picture or video comes up when the sort is "Random, some more often" (kept as a number: 1 is normal, 0 never).

/** The choices offered; any other number can be typed in the library. */
export const HOW_OFTEN = [0, 0.5, 1, 2, 3, 5, 10];

export const howOften = (w: number): string =>
  w <= 0 ? 'never' : w === 1 ? 'as usual' : w === 0.5 ? 'half as often' : w === 2 ? 'twice as often' : `${w}× as often`;
