// The Filter button of a library page: one small panel with every choice, and
// the row of chips that says what is on (filter.ts). A choice works at once;
// the list behind the panel is asked for again with it.

import { memo, useEffect, useRef, useState, type ReactNode } from 'react';
import type { Kind, Narrow, Span } from '../../api';
import { CloseIcon, FilterIcon } from '../../components/Icons';
import { holdCalm } from '../../calm';
import {
  chipsOf, dateSide, dateText, filterDates, FILTER_KINDS, FILTER_LENGTHS, FILTER_SHAPES, FILTER_SIZES, FILTER_WEIGHTS, sameSpan, tidy, without, type Choice,
} from '../../filter';
import { useLayer } from '../../keylayers';
import { count } from '../../text';
import { VIEWED_MS } from '../../viewed';

type Change = (f: Narrow | undefined) => void;

/** One row: a word, and its choices. */
function Row({ label, title, children }: { label: string; title?: string; children: ReactNode }) {
  return (
    <div className="filter-row" role="group" aria-label={label}>
      <span className="faint" title={title}>{label}</span>
      <div className="filter-choices">{children}</div>
    </div>
  );
}

function Pick({ on, label, title, onClick }: { on: boolean; label: string; title?: string; onClick: () => void }) {
  return <button type="button" className={`filter-pick${on ? ' on' : ''}`} aria-pressed={on} title={title} onClick={onClick}>{label}</button>;
}

/** A date box that follows the filter, and leaves what you are typing alone until it is a date. */
function DateBox({ value, side, label, onPick }: { value: number | null | undefined; side: 0 | 1; label: string; onPick: (v: number | null) => void }) {
  const [text, setText] = useState(() => dateText(value, side));
  useEffect(() => setText((t) => (dateSide(t, side) === (value ?? null) ? t : dateText(value, side))), [value, side]);
  return (
    <input type="date" className="filter-date" aria-label={label} title={label} value={text} onChange={(e) => {
      const t = e.target.value;
      setText(t);
      const v = dateSide(t, side);
      if (v != null || !t) onPick(v);
    }} />
  );
}

function Panel({ filter, page, shown, total, onChange }: { filter: Narrow | undefined; page: string; shown: number; total: number | null; onChange: Change }) {
  const f = filter ?? {};
  const set = (patch: Narrow) => onChange(tidy({ ...f, ...patch }));
  /** Press it: only that one; press it again: no limit any more. */
  const one = <K extends keyof Narrow>(key: K, list: Choice<NonNullable<Narrow[K]>>[]) => list.map((c) => {
    const on = Array.isArray(c.value) ? sameSpan(f[key] as Span | undefined, c.value as Span) : f[key] === c.value;
    return <Pick key={c.label} on={on} label={c.label} title={c.hint} onClick={() => set({ [key]: on ? undefined : c.value })} />;
  });
  const kind = (k: Kind) => {
    const was = f.kinds ?? [];
    set({ kinds: was.includes(k) ? was.filter((x) => x !== k) : [...was, k] });
  };
  const [more, setMore] = useState(false);
  const open = more || !!(f.shape || f.length || f.size || f.weight || f.noted);
  return (
    <>
      <Row label="Type">{FILTER_KINDS.map((k) => <Pick key={k.value} on={!!f.kinds?.includes(k.value)} label={k.label} onClick={() => kind(k.value)} />)}</Row>
      <Row label="Show">
        {page !== 'favourites' && one('favourite', [{ label: 'Favourites', value: true }, { label: 'Not favourites', value: false }])}
        <Pick on={!!f.untagged} label="No tags" title="No tag of its own, and none from its folders" onClick={() => set({ untagged: !f.untagged })} />
        {page !== 'viewed' && one('opened', [
          { label: 'Never opened', value: false, hint: `Never shown in the viewer for ${VIEWED_MS / 1000} seconds` },
          { label: 'Opened before', value: true },
        ])}
      </Row>
      <Row label="Date" title="When it was taken; if that isn’t known, the file’s date">
        {one('taken', filterDates())}
        <span className="filter-dates">
          <DateBox value={f.taken?.[0]} side={0} label="From this day" onPick={(v) => set({ taken: [v, f.taken?.[1] ?? null] })} />
          <span className="faint">to</span>
          <DateBox value={f.taken?.[1]} side={1} label="Up to this day" onPick={(v) => set({ taken: [f.taken?.[0] ?? null, v] })} />
        </span>
      </Row>
      {open && (
        <>
          <Row label="Shape">{one('shape', FILTER_SHAPES)}</Row>
          <Row label="Length" title="Videos, GIFs and music">{one('length', FILTER_LENGTHS)}</Row>
          <Row label="Size">{one('size', FILTER_SIZES)}</Row>
          <Row label="Comes up" title="How often it comes up when the sort is “Random, some more often”, in the river and in Random journey">{one('weight', FILTER_WEIGHTS)}</Row>
          <Row label="Note"><Pick on={!!f.noted} label="With a note" onClick={() => set({ noted: !f.noted })} /></Row>
        </>
      )}
      <div className="filter-foot">
        {!open && <button type="button" className="link" onClick={() => setMore(true)}>More: shape, length, size, how often it comes up…</button>}
        <span className="faint" role="status">{total == null ? `${count(shown)} items` : `${count(shown)} of ${count(total)} items`}</span>
        <button type="button" className="btn btn-sm" disabled={!filter} onClick={() => onChange(undefined)}>Clear all</button>
      </div>
    </>
  );
}

/** `shown` / `total`: how many things the page shows, and has without the filter (null: not known, or no filter). */
export const FilterButton = memo(function FilterButton({ filter, page, shown, total, onChange }: {
  filter: Narrow | undefined; page: string; shown: number; total: number | null; onChange: Change;
}) {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const away = (e: Event) => {
      if (!ref.current?.contains(e.target as Node)) setOpen(false);
    };
    window.addEventListener('mousedown', away);
    // Nothing behind changes by itself while it is open (calm.ts).
    holdCalm('filter', true);
    return () => {
      window.removeEventListener('mousedown', away);
      holdCalm('filter', false);
    };
  }, [open]);
  useLayer(open, {
    name: 'filter', modal: true, el: () => ref.current, onClose: () => setOpen(false),
    onKey: (e) => {
      if (e.key !== 'Escape') return false;
      setOpen(false);
      return true;
    },
  });
  const n = chipsOf(filter).length;
  return (
    <div className="dropdown" ref={ref}>
      <button type="button" className={`btn btn-sm${n ? ' accent-soft' : ''}`} aria-expanded={open} aria-haspopup="dialog"
        title="Show only some of these: by type, date, size, never opened…" onClick={() => setOpen((o) => !o)}>
        <FilterIcon size={14} /> Filter{n ? ` · ${n}` : ''}
      </button>
      {open && (
        <div className="menu right filter-panel" role="dialog" aria-label="Filter">
          <Panel filter={filter} page={page} shown={shown} total={total} onChange={onChange} />
        </div>
      )}
    </div>
  );
});

/** What is on, under the page's title: one chip each, its × takes it off. */
export const FilterChips = memo(function FilterChips({ filter, onChange }: { filter: Narrow | undefined; onChange: Change }) {
  const chips = chipsOf(filter);
  if (!chips.length) return null;
  return (
    <div className="filter-chips" role="group" aria-label="Filter">
      <span className="faint">Only</span>
      {chips.map((c) => (
        <span key={c.key} className="chip accent">{c.label}
          <button type="button" aria-label={`Take off: ${c.label}`} title="Take this one off" onClick={() => onChange(without(filter, c.key))}><CloseIcon size={11} /></button>
        </span>
      ))}
      {chips.length > 1 && <button type="button" className="link" onClick={() => onChange(undefined)}>Clear all</button>}
    </div>
  );
});
