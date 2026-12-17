// Choosing a destination folder: "Move to…", "Copy to…", "Play a folder".

import { useRef, useState } from 'react';
import type { FolderCard } from '../api';
import { count, errText, fold } from '../text';
import { NO_FOLDER } from '../words';
import { Modal } from './Dialogs';
import { ClockIcon, FolderIcon, PlusIcon } from './Icons';

/** A row of the list: a folder (null: not in a folder), or the new folder named in the search box. */
export interface PickRow { key: string; folder: number | null | 'new'; recent?: boolean }

const pathOf = (f: FolderCard) => f.path.map((c) => c.name).join(' › ');

/**
 * The rows for what is typed. Nothing typed: the folders used last, then every folder in its tree. Typed: the
 * folders it matches, names that start with it first (Enter takes the first), then the new folder it could be.
 */
export function pickRows(folders: FolderCard[], typed: string, o: { recent?: readonly number[]; canMake?: boolean; under?: number | null } = {}): PickRow[] {
  const q = fold(typed);
  const row = (f: FolderCard): PickRow => ({ key: String(f.id), folder: f.id });
  if (!q) {
    const known = new Set(folders.map((f) => f.id));
    const recent = (o.recent ?? []).filter((id) => known.has(id)).map((id): PickRow => ({ key: `r${id}`, folder: id, recent: true }));
    return [...recent, { key: 'top', folder: null }, ...folders.map(row)];
  }
  // 0: the name starts with it, 1: the name has it, 2: only a folder above it has.
  const rank = (f: FolderCard) => {
    const n = fold(f.name);
    return n.startsWith(q) ? 0 : n.includes(q) ? 1 : fold(`${f.path.map((c) => c.name).join(' ')} ${f.name}`).includes(q) ? 2 : 3;
  };
  const hits = folders.map((f, i) => [rank(f), i, f] as const).filter(([r]) => r < 3).sort((a, b) => a[0] - b[0] || a[1] - b[1]).map(([, , f]) => row(f));
  // (Not when that folder is there already, in that place.)
  const there = folders.some((f) => f.parentId === (o.under ?? null) && fold(f.name) === q);
  return o.canMake && !there ? [...hits, { key: 'new', folder: 'new' }] : hits;
}

/**
 * Choose a destination folder (or none at all), from every folder. Typing filters the
 * list (by name or path); ↑/↓ choose, Enter confirms, a double-click confirms that row.
 * Nothing is chosen at first, so Enter never moves anything by accident.
 */
export function FolderPicker(props: {
  title: string;
  folders: FolderCard[];
  exclude?: number[];
  confirm: string;
  topLabel?: string;
  /** The folders used last (newest first), on top of the list. */
  recent?: readonly number[];
  /** Make a folder (null: not inside another one); the answer is its number. Without it none can be made here. */
  onCreate?: (parent: number | null, name: string) => Promise<number>;
  onPick: (folder: number | null) => Promise<void> | void;
  onClose: () => void;
}) {
  /** The chosen row (its key), or null: nothing chosen yet. */
  const [sel, setSel] = useState<string | null>(null);
  const [q, setQ] = useState('');
  /** The folder chosen by hand last: a new folder named in the search box goes inside it. */
  const [under, setUnder] = useState<number | null>(null);
  /** "New folder here" is open: where it goes, and its name. */
  const [making, setMaking] = useState<{ parent: number | null; name: string } | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const listRef = useRef<HTMLDivElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const excluded = new Set<number>();
  for (const x of props.exclude ?? []) {
    excluded.add(x);
    for (const f of props.folders) if (f.path.some((c) => c.id === x)) excluded.add(f.id);
  }
  const folders = props.folders.filter((f) => !excluded.has(f.id));
  const byId = new Map(folders.map((f) => [f.id, f]));
  const rowsFor = (typed: string) => pickRows(folders, typed, { recent: props.recent, canMake: !!props.onCreate, under });
  const rows = rowsFor(q);
  const chosen = rows.find((r) => r.key === sel);
  const nameOf = (id: number | null) => (id == null ? null : props.folders.find((f) => f.id === id)?.name ?? 'the chosen folder');
  const inside = (id: number | null) => (id == null ? '' : ` in “${nameOf(id)}”`);

  /** `passing`: an arrow key on its way through what was found. That isn't where a new folder should go. */
  const choose = (r: PickRow, passing = false) => {
    setSel(r.key);
    if (r.folder !== 'new' && !passing) setUnder(r.folder);
  };
  const show = (key: string) => requestAnimationFrame(() => listRef.current?.querySelector<HTMLElement>(`[data-row="${key}"]`)?.scrollIntoView({ block: 'nearest' }));
  /** A folder was made here: it is the chosen one now. */
  const made = (id: number) => {
    setQ('');
    setMaking(null);
    setSel(String(id));
    setUnder(id);
    search.current?.focus();
    show(String(id));
  };
  const pick = async (r: PickRow | undefined = chosen) => {
    if (!r || busy) return;
    setBusy(true);
    setErr(null);
    try {
      let to = r.folder;
      if (to === 'new') {
        to = await props.onCreate!(under, q.trim());
        made(to); // (Should the move itself fail, it is there and chosen.)
      }
      await props.onPick(to);
      props.onClose();
    } catch (e) {
      setErr(errText(e));
      setBusy(false);
    }
  };
  const make = async () => {
    if (!making || busy) return;
    setBusy(true);
    setErr(null);
    try {
      made(await props.onCreate!(making.parent, making.name.trim()));
    } catch (e) {
      setErr(errText(e));
    }
    setBusy(false);
  };
  const step = (d: number) => {
    if (!rows.length) return;
    const i = rows.findIndex((r) => r.key === sel);
    const next = rows[Math.max(0, Math.min(rows.length - 1, i < 0 ? (d > 0 ? 0 : rows.length - 1) : i + d))];
    choose(next, !!q.trim());
    show(next.key);
  };
  const line = (r: PickRow) => {
    const f = typeof r.folder === 'number' ? byId.get(r.folder) : undefined;
    const flat = !!q || r.recent;
    return (
      <button type="button" role="option" data-row={r.key} aria-selected={sel === r.key} key={r.key}
        className={`picker-row${sel === r.key ? ' on' : ''}`} style={f && !flat ? { paddingLeft: 14 + f.depth * 18 } : undefined}
        onClick={() => choose(r)} onDoubleClick={() => void pick(r)}>
        {r.folder === 'new' ? <><PlusIcon size={15} /> New folder “{q.trim()}”{inside(under)}</>
          : <><FolderIcon size={15} /> {f?.name ?? props.topLabel ?? NO_FOLDER}</>}
        {flat && f && f.path.length > 0 && <span className="faint picker-path">{pathOf(f)}</span>}
      </button>
    );
  };
  const recent = rows.filter((r) => r.recent);
  return (
    <Modal title={props.title} onClose={props.onClose} onKey={(e) => {
      // Esc in "New folder here" only closes that.
      if (e.key !== 'Escape' || !making) return false;
      setMaking(null);
      search.current?.focus();
      return true;
    }}>
      <input ref={search} type="search" className="input" placeholder={`Type a folder’s name (${count(props.folders.length)} folders)…`} value={q} autoFocus
        aria-label="Search folders" autoComplete="off" spellCheck={false}
        onChange={(e) => {
          setQ(e.target.value);
          // The best match is chosen as you type, so Enter takes it.
          setSel(e.target.value.trim() ? rowsFor(e.target.value)[0]?.key ?? null : null);
        }}
        onKeyDown={(e) => {
          if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
            e.preventDefault();
            step(e.key === 'ArrowDown' ? 1 : -1);
          } else if (e.key === 'Enter') {
            e.preventDefault();
            if (!e.repeat) void pick();
          }
        }} />
      <div className="picker" role="listbox" aria-label="Folders" ref={listRef}>
        {recent.length > 0 && <div className="picker-head"><ClockIcon size={12} /> Used last</div>}
        {recent.map(line)}
        {recent.length > 0 && <div className="picker-head">All folders</div>}
        {rows.filter((r) => !r.recent).map(line)}
        {!rows.length && <p className="faint" style={{ padding: '8px 12px' }}>No folder matches “{q}”.</p>}
      </div>
      {making && (
        <form className="row picker-new" onSubmit={(e) => { e.preventDefault(); void make(); }}>
          <label htmlFor="picker-new-name" className="ellipsis">New folder{inside(making.parent)}:</label>
          <input id="picker-new-name" className="input" style={{ flex: 1, minWidth: 120 }} value={making.name} autoFocus autoComplete="off"
            placeholder="Its name" onChange={(e) => setMaking({ ...making, name: e.target.value })} />
          <button type="submit" className="btn" disabled={busy || !making.name.trim()}>Make it</button>
        </form>
      )}
      {err && <div className="error" role="alert">{err}</div>}
      <div className="row" style={{ justifyContent: 'flex-end' }}>
        {props.onCreate && !making && (
          <button type="button" className="btn" style={{ marginRight: 'auto' }}
            title={chosen && typeof chosen.folder === 'number' ? `Makes a folder inside “${nameOf(chosen.folder)}”` : 'Choose a folder first to make it inside that one'}
            onClick={() => setMaking({ parent: chosen && typeof chosen.folder === 'number' ? chosen.folder : null, name: '' })}>
            <PlusIcon size={14} /> New folder here…
          </button>
        )}
        <button type="button" className="btn" style={props.onCreate && making ? { marginLeft: 'auto' } : undefined} onClick={props.onClose}>Cancel</button>
        <button type="button" className="btn btn-primary" disabled={!chosen || busy} title={!chosen ? 'Choose a folder first' : undefined}
          onClick={() => void pick()}>{props.confirm}</button>
      </div>
    </Modal>
  );
}
