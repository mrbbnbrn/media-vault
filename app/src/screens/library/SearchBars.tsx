// The library's search bar: tags, names and people, everywhere or only inside
// the folder that is open.

import { useEffect, useRef, useState } from 'react';
import { type FolderCard, type TagCount } from '../../api';
import { ClockIcon, CloseIcon, FolderIcon, FaceIcon, SearchIcon, TagIcon } from '../../components/Icons';
import { peopleInText } from '../../peoplelogic';
import { lastSearches, nameWords, type Search } from '../../searches';
import { searchTitle } from './helpers';

export type SearchValue = Search;

/** Asked to search inside a folder (Ctrl+F in it, or its menu); `n` is new each time. */
export interface SeekIn { folder: number | null; n: number }

/** Search by tags, names and people (a folder or person folder can be opened from it too). */
export function SearchBar(props: {
  tags: TagCount[]; folders: FolderCard[]; value: SearchValue; onChange: (v: SearchValue) => void; onOpenFolder: (id: number) => void; onEscape: () => void;
  /** The folder that is open: the search can stay inside it. */
  here?: number | null;
  seek?: SeekIn | null;
}) {
  const [text, setText] = useState('');
  const [focus, setFocus] = useState(false);
  const [hi, setHi] = useState(0);
  const box = useRef<HTMLInputElement>(null);
  // Only inside this folder, chosen before there is anything to search for.
  const [scope, setScope] = useState<number | null>(null);
  useEffect(() => setScope(null), [props.here, props.value.within]);
  const { seek } = props;
  useEffect(() => {
    if (!seek) return;
    setScope(seek.folder);
    box.current?.focus();
  }, [seek]);
  const within = props.value.within ?? scope ?? undefined;
  const folderName = (id: number) => props.folders.find((f) => f.id === id)?.name ?? 'this folder';
  const [past, setPast] = useState<Search[]>([]);
  useEffect(() => {
    if (focus) lastSearches().then(setPast, () => {});
  }, [focus]);
  const fold = (x: string) => x.toLocaleLowerCase('tr').replace(/ı/g, 'i').replace(/\u0307/g, '');
  const q = fold(text.trim());
  const { tags, names, people } = props.value;
  const starts = (x: string) => Number(!fold(x).startsWith(q));
  const tagHits = props.tags
    .filter((t) => !tags.some((v) => v.toLowerCase() === t.name.toLowerCase()))
    .filter((t) => !q || fold(t.name).includes(q))
    .sort((a, b) => starts(a.name) - starts(b.name))
    .slice(0, 8);
  // People (person folders) and other folders whose name matches.
  const personHits = props.folders
    .filter((f) => f.person && !people.includes(f.id) && (!q || fold(f.name).includes(q)))
    .sort((a, b) => starts(a.name) - starts(b.name))
    .slice(0, q ? 5 : 3);
  const folderHits = q
    ? props.folders.filter((f) => !f.person && fold(f.name).includes(q) && (within == null || f.path.some((c) => c.id === within))).sort((a, b) => starts(a.name) - starts(b.name)).slice(0, 5)
    : [];
  // "Baran + Ayşe": photos with both of them.
  const together = (peopleInText(text, props.folders) ?? []).filter((id) => !people.includes(id));
  type Opt =
    | { t: 'people'; ids: number[]; name: string; hint: string }
    | { t: 'person'; id: number; name: string; hint: string }
    | { t: 'tag'; name: string; hint: string }
    | { t: 'folder'; id: number; name: string; hint: string }
    | { t: 'past'; search: Search; name: string }
    | { t: 'name'; words: string[] };
  const words = nameWords(text);
  const any = tags.length || names.length || people.length;
  const opts: Opt[] = [
    // (The last searches, as long as nothing is typed or chosen; inside a folder those of that folder.)
    // (One in a folder, or for a person, that is gone by now finds nothing.)
    ...(q || any ? [] : past.filter((s) => (within == null || s.within === within) && [...s.people, ...(s.within != null ? [s.within] : [])].every((id) => props.folders.some((f) => f.id === id))).slice(0, 4)
      .map((s): Opt => ({ t: 'past', search: s, name: searchTitle(s, props.folders) }))),
    ...(together.length >= 2 ? [{ t: 'people', ids: together, name: together.map((id) => props.folders.find((f) => f.id === id)?.name ?? '').join(' + '), hint: 'together in a photo' } as Opt] : []),
    ...personHits.map((f): Opt => ({ t: 'person', id: f.id, name: f.name, hint: 'person' })),
    ...tagHits.map((t): Opt => ({
      t: 'tag', name: t.name,
      hint: `${t.items ? `${t.items} items` : ''}${t.items && t.folders ? ' · ' : ''}${t.folders ? `${t.folders} folders` : ''}`,
    })),
    ...folderHits.map((f): Opt => ({ t: 'folder', id: f.id, name: f.name, hint: f.path.length ? f.path.map((c) => c.name).join(' › ') : 'open folder' })),
    ...(words.length ? [{ t: 'name', words } as Opt] : []),
  ];
  const change = (v: Partial<SearchValue>) => props.onChange({ tags, names, people, ...(within != null ? { within } : {}), ...v });
  /** Search everywhere again. */
  const everywhere = () => {
    setScope(null);
    if (props.value.within != null) props.onChange({ tags, names, people });
    box.current?.focus();
  };
  const choose = (o: Opt | undefined) => {
    if (!o) return;
    if (o.t === 'people') change({ people: [...people, ...o.ids] });
    else if (o.t === 'person') change({ people: [...people, o.id] });
    else if (o.t === 'tag') change({ tags: [...tags, o.name] });
    else if (o.t === 'folder') props.onOpenFolder(o.id);
    else if (o.t === 'past') props.onChange(o.search);
    else change({ names: [...names, ...o.words.filter((w) => !names.includes(w))] });
    setText('');
    setHi(0);
  };
  const personName = (id: number) => props.folders.find((f) => f.id === id)?.name ?? 'person';
  return (
    <div className="search">
      <SearchIcon />
      {within != null && (
        <span className="chip accent within" title="Only this folder and its subfolders are searched"><FolderIcon size={11} /> <span className="ellipsis">in “{folderName(within)}”</span>
          <button type="button" aria-label="Search everywhere" title="Search everywhere" onClick={everywhere}><CloseIcon size={11} /></button>
        </span>
      )}
      {people.map((p) => (
        <span key={`p${p}`} className="chip accent"><FaceIcon size={11} /> {personName(p)}
          <button type="button" aria-label={`Remove ${personName(p)}`} onClick={() => change({ people: people.filter((x) => x !== p) })}><CloseIcon size={11} /></button>
        </span>
      ))}
      {tags.map((t) => (
        <span key={`t${t}`} className="chip accent"><TagIcon size={11} /> {t}
          <button type="button" aria-label={`Remove tag ${t}`} onClick={() => change({ tags: tags.filter((x) => x !== t) })}><CloseIcon size={11} /></button>
        </span>
      ))}
      {names.map((n) => (
        <span key={`n${n}`} className="chip name">“{n}” in name
          <button type="button" aria-label={`Remove ${n}`} onClick={() => change({ names: names.filter((x) => x !== n) })}><CloseIcon size={11} /></button>
        </span>
      ))}
      <label htmlFor="lib-search" className="sr-only">Search people, tags, folders or file names</label>
      <input id="lib-search" ref={box} value={text} placeholder={any ? 'Narrow down…' : 'Search people, tags, folders or file names…'} autoComplete="off"
        onFocus={() => setFocus(true)} onBlur={() => setTimeout(() => {
          if (document.activeElement === box.current) return;
          setFocus(false);
          // (Left without searching: the next search is everywhere again.)
          if (!box.current?.value) setScope(null);
        }, 150)}
        onChange={(e) => { setText(e.target.value); setHi(0); }}
        onKeyDown={(e) => {
          if (e.key === 'Enter') { e.preventDefault(); choose(opts[hi]); }
          else if (e.key === 'ArrowDown') { e.preventDefault(); setHi((h) => Math.min(h + 1, opts.length - 1)); }
          else if (e.key === 'ArrowUp') { e.preventDefault(); setHi((h) => Math.max(h - 1, 0)); }
          else if (e.key === 'Backspace' && !text && (any || within != null)) {
            if (names.length) change({ names: names.slice(0, -1) });
            else if (tags.length) change({ tags: tags.slice(0, -1) });
            else if (people.length) change({ people: people.slice(0, -1) });
            else everywhere();
          } else if (e.key === 'Escape') {
            // Esc clears what you typed; Esc again leaves the search.
            if (text) setText('');
            else {
              (e.target as HTMLInputElement).blur();
              props.onEscape();
            }
          }
        }} />
      {focus && within == null && !any && props.here != null && (
        <button type="button" className="chip dashed within" title="Search only this folder and its subfolders (Ctrl+F does this too)"
          onMouseDown={(e) => { e.preventDefault(); setScope(props.here ?? null); }}><span className="ellipsis">only in “{folderName(props.here)}”</span></button>
      )}
      {focus && opts.length > 0 && (
        <div className="menu suggest" role="listbox">
          {opts.map((o, i) => (
            <button key={o.t === 'name' ? 'name' : o.t === 'people' ? 'people' : o.t === 'past' ? `past${i}` : `${o.t}${'id' in o ? o.id : o.name}`} type="button" role="option" aria-selected={i === hi}
              className={`menu-item${i === hi ? ' on' : ''}`} onMouseDown={(e) => { e.preventDefault(); choose(o); }}>
              {o.t === 'person' || o.t === 'people' ? <><FaceIcon size={13} /> {o.name}<span className="hint">{o.hint}</span></>
                : o.t === 'tag' ? <><TagIcon size={13} /> {o.name}<span className="hint">{o.hint}</span></>
                : o.t === 'folder' ? <><FolderIcon size={13} /> {o.name}<span className="hint">{o.hint}</span></>
                : o.t === 'past' ? <><ClockIcon size={13} /> <span className="past">{o.name}</span><span className="hint">last searched</span></>
                : <><SearchIcon size={13} /> File name contains {o.words.map((w) => `“${w}”`).join(' and ')}{within != null || o.words.length > 1 ? <span className="hint">{[o.words.length > 1 ? 'in any order; "in quotes" stays together' : '', within != null ? `in “${folderName(within)}”` : ''].filter(Boolean).join(' · ')}</span> : null}</>}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
