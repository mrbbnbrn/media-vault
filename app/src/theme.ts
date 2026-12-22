// Accent colour handling. The app is always dark; only the accent changes.

export const ACCENTS: { name: string; hex: string }[] = [
  { name: 'Teal', hex: '#2ec4b6' },
  { name: 'Blue', hex: '#5b9cf0' },
  { name: 'Violet', hex: '#a78bfa' },
  { name: 'Amber', hex: '#e8a54b' },
  { name: 'Rose', hex: '#f07a8c' },
  { name: 'Lime', hex: '#9ccc54' },
];

export const DEFAULT_ACCENT = '#2ec4b6';
const GROUND = '#0d0e10';

export function isHex(s: string): boolean {
  return /^#[0-9a-fA-F]{6}$/.test(s);
}

function rgb(hex: string): [number, number, number] {
  return [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16)) as [number, number, number];
}

/** Blend `hex` over `base`: t = 0 gives base, t = 1 gives hex. */
export function mix(hex: string, base: string, t: number): string {
  const a = rgb(hex);
  const b = rgb(base);
  return '#' + a.map((v, i) => Math.round(b[i] + (v - b[i]) * t).toString(16).padStart(2, '0')).join('');
}

/** WCAG relative luminance, 0..1. */
export function luminance(hex: string): number {
  const [r, g, b] = rgb(hex).map((v) => {
    const c = v / 255;
    return c <= 0.03928 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

/** Text colour that stays readable on top of the accent. */
export function onAccent(hex: string): string {
  return luminance(hex) > 0.18 ? '#0a1214' : '#ffffff';
}

/** The lightest background links, switches and buttons are drawn on (the cards of the Graphite style). */
const LIGHTEST = '#222327';
/** How much an accent has to stand out from it, at least. */
const STAND_OUT = 3;

/** How well two colours can be told apart (WCAG: 1 = the same, 21 = black and white). */
export function contrast(a: string, b: string): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
}

/** The accent as it is used: a colour too dark to see on the background gets lighter until it stands out. */
export function visibleAccent(accent: string): string {
  const a = isHex(accent) ? accent.toLowerCase() : DEFAULT_ACCENT;
  // First as bright as this colour gets (still the same colour), then paler.
  const most = Math.max(...rgb(a));
  const bright = '#' + rgb(a).map((v) => (most ? Math.round((v / most) * 255) : 255).toString(16).padStart(2, '0')).join('');
  for (const [from, to] of [[a, bright], [bright, '#ffffff']]) {
    for (let t = 0; t <= 50; t++) {
      const c = mix(to, from, t / 50);
      if (contrast(c, LIGHTEST) >= STAND_OUT) return c;
    }
  }
  return DEFAULT_ACCENT;
}

export function accentVars(accent: string): Record<string, string> {
  const a = visibleAccent(accent);
  return {
    '--accent': a,
    '--on-accent': onAccent(a),
    '--accent-soft': mix(a, GROUND, 0.16),
    '--accent-soft-2': mix(a, GROUND, 0.1),
    '--accent-border': mix(a, GROUND, 0.35),
    '--accent-text': mix(a, '#ffffff', 0.55),
    '--accent-ring': a + '99',
  };
}

export function applyAccent(accent: string): void {
  const root = document.documentElement;
  for (const [k, v] of Object.entries(accentVars(accent))) root.style.setProperty(k, v);
}

export function formatBytes(n: number | null): string {
  if (n == null) return '';
  if (n < 1e6) return `${Math.max(1, Math.round(n / 1e3))} KB`;
  if (n < 1e9) return `${(n / 1e6).toFixed(0)} MB`;
  return `${(n / 1e9).toFixed(n < 1e10 ? 1 : 0)} GB`;
}
