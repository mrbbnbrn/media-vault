// The web engine can remember what is typed into text fields, unencrypted on disk. That is switched
// off in the backend (engine.rs); every text field says so itself too, so a new one can't slip through.
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';

const files = (dir: string): string[] =>
  readdirSync(dir, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? files(join(dir, e.name)) : e.name.endsWith('.tsx') ? [join(dir, e.name)] : []));

/** Every <input> / <textarea> tag of a file, whole (a ">" inside {…} doesn't end it). */
function tags(src: string): string[] {
  const out: string[] = [];
  for (const m of src.matchAll(/<(input|textarea)\b/g)) {
    let depth = 0;
    let j = m.index + m[0].length;
    for (; j < src.length; j++) {
      if (src[j] === '{') depth++;
      else if (src[j] === '}') depth--;
      else if (src[j] === '>' && depth === 0) break;
    }
    out.push(src.slice(m.index, j));
  }
  return out;
}

describe('text fields', () => {
  it('never offer or keep what was typed', () => {
    const all = files(import.meta.dirname).flatMap((f) => tags(readFileSync(f, 'utf8')).map((t) => ({ f, t })));
    expect(all.length).toBeGreaterThan(30);
    const open = all.filter(({ t }) => !/type="(range|checkbox|radio|file|color|number|date)"/.test(t) && !/autoComplete="(off|new-password|current-password)"/.test(t));
    expect(open.map(({ f, t }) => `${f}: ${t.slice(0, 60)}`)).toEqual([]);
  });
});
