// Small text helpers used all over the window (they used to be copied into
// many files).

/** An error as text for a message ("Error: " and the like left out). */
export const errText = (e: unknown): string => (e instanceof Error ? e.message : typeof e === 'string' ? e : String(e));

const nf = new Intl.NumberFormat();
/**
 * A number with its thousands marked ("1,240"). One kept formatter: `toLocaleString()` sets up
 * a new one each time, and with very many folders that took longer than drawing them.
 */
export const count = (n: number): string => nf.format(n);

/**
 * For comparing names regardless of case and accents (Turkish dotted/dotless
 * i included): "İstanbul", "istanbul" and "ıstanbul" all match.
 */
export function fold(x: string): string {
  return x.toLocaleLowerCase('tr').replace(/ı/g, 'i').normalize('NFD').replace(/[̀-ͯ]/g, '').trim();
}
