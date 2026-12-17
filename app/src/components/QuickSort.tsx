// Quick sort: go through a folder one item at a time and send each one to
// another folder. The search box always has the focus: type part of a folder
// name and press Enter. Most-used folders and suggestions (the person folder
// of a recognised face) are one click away. "#tag" tags instead.

import { count, errText, fold } from '../text';
import { tagsUsed } from '../tagactions';
import { NO_FOLDER } from '../words';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { onlyShown } from '../kinds';
import { api, mediaUrl, thumbUrl, type FolderCard, type Item } from '../api';
import { isRedoKey, plural, type Did } from '../undo';
import { FaceIcon, FolderIcon, TagIcon, TrashIcon } from './Icons';
import { useLayer } from '../keylayers';
import { emptyWhenGone } from '../videopool';


type Done = { kind: 'move' | 'trash' | 'tag'; item: Item; index: number; label: string };

export function QuickSort(props: {
  source: FolderCard | null;
  /** Exactly these instead of a folder (what an import just brought), and what they are called. */
  only?: { ids: number[]; name: string };
  folders: FolderCard[];
  /** How often each folder was a destination (most-used buttons). */
  moveStats: Record<number, number>;
  onMoved: (folder: number) => void;
  /** Record an undoable action (the library's Ctrl+Z history). */
  did: Did;
  /** Undo the last action; false when there was nothing to undo or it didn't work. */
  undo: () => Promise<boolean>;
  /** Do the last undone action again; false when that isn't possible. */
  redo: () => Promise<boolean>;
  onClose: (changed: boolean) => void;
}) {
  const { only } = props;
  /** The folder sorted (undefined: these items, wherever they are). */
  const sourceId = only ? undefined : props.source?.id ?? null;
  const [withSub, setWithSub] = useState(false);
  const [queue, setQueue] = useState<Item[] | null>(null);
  const [index, setIndex] = useState(0);
  const [text, setText] = useState('');
  const [hi, setHi] = useState(0);
  const [note, setNote] = useState<string | null>(null);
  const [sorted, setSorted] = useState(0);
  const [suggest, setSuggest] = useState<{ folder: number; reason: 'face' | 'look' }[]>([]);
  const history = useRef<Done[]>([]);
  /** What was undone here, for Ctrl+Y (anything new clears it). */
  const undone = useRef<Done[]>([]);
  const note1 = (d: Done) => {
    history.current.push(d);
    undone.current = [];
  };
  // Folders made here: the library's own list only catches up when this closes.
  const [made, setMade] = useState<FolderCard[]>([]);
  const folders = useMemo(() => [...made.filter((m) => !props.folders.some((f) => f.id === m.id)), ...props.folders], [made, props.folders]);
  // One thing at a time: Enter (or Delete) held down, or pressed again before the first one was
  // done, acted on the same picture twice and then took the next one out of the list unseen.
  const working = useRef(false);
  const oneAtATime = async (fn: () => Promise<void>) => {
    if (working.current) return;
    working.current = true;
    try {
      await fn();
    } catch (e) {
      setNote(errText(e));
    } finally {
      working.current = false;
    }
  };
  const input = useRef<HTMLInputElement>(null);
  const changed = useRef(false);
  const memKey = only ? null : `quicksort:${sourceId ?? 'top'}`;

  // The most-used folders, fixed for this session so buttons don't jump around.
  const frequent = useMemo(() => {
    const byId = new Map(props.folders.map((f) => [f.id, f]));
    return Object.entries(props.moveStats)
      .map(([id, n]) => [Number(id), n] as const)
      .filter(([id]) => byId.has(id) && id !== sourceId)
      .sort((a, b) => b[1] - a[1])
      .slice(0, 10)
      .map(([id]) => byId.get(id)!);
  }, []); // eslint-disable-line react-hooks/exhaustive-deps

  // Load the queue; start where you stopped last time.
  useEffect(() => {
    let live = true;
    (async () => {
      // Sorting goes by what you see: music and other files are left where they are (kinds.ts).
      const list = onlyShown(await (only ? api.itemsByIds(only.ids) : api.queryItems({ folder: sourceId, recursive: withSub })));
      list.sort((a, b) => a.takenAt - b.takenAt || a.id - b.id);
      if (!live) return;
      setQueue(list);
      const last = memKey ? Number(await api.uiGet(memKey).catch(() => null)) : 0;
      const at = last ? list.findIndex((i) => i.id === last) : -1;
      setIndex(at >= 0 ? at : 0);
    })().catch(() => setQueue([]));
    return () => {
      live = false;
    };
  }, [withSub]); // eslint-disable-line react-hooks/exhaustive-deps

  const cur = queue?.[index] ?? null;
  useEffect(() => {
    if (cur && memKey) api.uiSet(memKey, String(cur.id)).catch(() => {});
    setSuggest([]);
    if (!cur) return;
    let live = true;
    api.suggestFolders(cur.id).then((s) => live && setSuggest(s)).catch(() => {});
    // Load the next one ahead of time.
    const next = queue?.[index + 1];
    if (next && next.kind !== 'video') new Image().src = mediaUrl(next.id);
    return () => {
      live = false;
    };
  }, [cur?.id]); // eslint-disable-line react-hooks/exhaustive-deps

  // A dialog (keylayers.ts): keys typed here never reach the library; back closes it.
  const rootRef = useRef<HTMLDivElement>(null);
  useLayer(true, { name: 'quick sort', modal: true, el: () => rootRef.current, onKey: () => false, onBack: () => props.onClose(changed.current) });
  // The search box keeps the focus.
  useEffect(() => {
    const t = setInterval(() => {
      if (document.activeElement !== input.current && !document.querySelector('[aria-modal="true"]')) input.current?.focus();
    }, 300);
    return () => clearInterval(t);
  }, []);
  useEffect(() => {
    if (!note) return;
    const t = setTimeout(() => setNote(null), 2500);
    return () => clearTimeout(t);
  }, [note]);

  const pathOf = (f: FolderCard) => (f.path.length ? `${f.path.map((c) => c.name).join(' › ')} › ` : '') + f.name;
  const q = fold(text.trim());
  const tagMode = text.trim().startsWith('#');
  type Opt = { t: 'folder'; f: FolderCard } | { t: 'create'; name: string } | { t: 'tag'; name: string };
  const opts: Opt[] = useMemo(() => {
    if (!q) return [];
    if (tagMode) {
      const name = text.trim().replace(/^#+/, '').trim();
      return name ? [{ t: 'tag', name }] : [];
    }
    const hits = folders
      .filter((f) => f.id !== sourceId && fold(pathOf(f)).includes(q))
      .sort((a, b) =>
        Number(!fold(a.name).startsWith(q)) - Number(!fold(b.name).startsWith(q))
        || (props.moveStats[b.id] ?? 0) - (props.moveStats[a.id] ?? 0)
        || a.name.localeCompare(b.name))
      .slice(0, 8)
      .map((f): Opt => ({ t: 'folder', f }));
    const exact = folders.some((f) => fold(f.name) === q);
    return exact ? hits : [...hits, { t: 'create', name: text.trim() }];
  }, [q, tagMode, folders]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => setHi(0), [q]);

  const advanceAfterRemove = useCallback((at: number) => {
    setQueue((qu) => (qu ? qu.filter((_, k) => k !== at) : qu));
    setIndex((i) => i); // the next item slides into this place
  }, []);

  const move = async (folder: number, name: string) => {
    if (!cur) return;
    const item = cur;
    const at = index;
    await api.moveItems([item.id], folder);
    props.did(`Moved “${item.name}” to “${name}”`, () => api.moveItems([item.id], item.folderId), () => api.moveItems([item.id], folder));
    props.onMoved(folder);
    note1({ kind: 'move', item, index: at, label: name });
    changed.current = true;
    setSorted((n) => n + 1);
    setNote(`Sent to “${name}”`);
    setText('');
    advanceAfterRemove(at);
  };
  const send = (folder: number, name: string) => oneAtATime(() => move(folder, name));
  const create = (name: string) => oneAtATime(async () => {
    const id = await api.createFolder(null, name);
    changed.current = true;
    setMade((m) => [...m, {
      id, parentId: null, name, path: [], depth: 0, items: 0, directItems: 0, subfolders: 0, cover: null, coverKind: null, tags: [],
      pinned: false, color: null, emoji: null, person: false, samples: [], note: null, createdAt: 0, bytes: 0,
    }]);
    await move(id, name);
  });
  const tag = (name: string) => oneAtATime(async () => {
    if (!cur) return;
    const item = cur;
    const added = await api.tagItems([item.id], [name]);
    const real = added.some(([, ids]) => ids.length);
    if (real) {
      props.did(`Tagged “${item.name}” #${name}`, () => api.untagItems([item.id], name), () => api.tagItems([item.id], [name]));
      // (Only then: undoing "already tagged" would undo the action before it.)
      note1({ kind: 'tag', item, index, label: name });
      changed.current = true;
    }
    void tagsUsed([name]);
    setNote(real ? `Tagged #${name}` : `Already tagged #${name}`);
    setText('');
  });
  const trash = () => oneAtATime(async () => {
    if (!cur) return;
    const item = cur;
    const at = index;
    await api.deleteItems([item.id]);
    props.did(`Moved “${item.name}” to the trash`, () => api.restoreItems([item.id]), () => api.deleteItems([item.id]));
    note1({ kind: 'trash', item, index: at, label: '' });
    changed.current = true;
    setSorted((n) => n + 1);
    setNote('Moved to the trash');
    advanceAfterRemove(at);
  });
  const undoLast = () => oneAtATime(async () => {
    const h = history.current[history.current.length - 1];
    if (!h) return;
    if (!(await props.undo())) {
      setNote('Couldn’t undo that');
      return;
    }
    history.current.pop();
    undone.current.push(h);
    if (h.kind !== 'tag') {
      setQueue((qu) => {
        if (!qu) return qu;
        const n = [...qu];
        n.splice(Math.min(h.index, n.length), 0, h.item);
        return n;
      });
      setSorted((n) => Math.max(0, n - 1));
    }
    setIndex(h.index);
    setNote('Undone');
  });
  const redoLast = () => oneAtATime(async () => {
    const h = undone.current[undone.current.length - 1];
    if (!h) return;
    if (!(await props.redo())) {
      setNote('Couldn’t do that again');
      return;
    }
    undone.current.pop();
    history.current.push(h);
    if (h.kind === 'tag') setIndex(h.index);
    else {
      setQueue((qu) => (qu ? qu.filter((x) => x.id !== h.item.id) : qu));
      setIndex(h.index);
      setSorted((n) => n + 1);
    }
    setNote('Done again');
  });
  const choose = (o: Opt | undefined) => {
    if (!o) return;
    if (o.t === 'folder') send(o.f.id, o.f.name);
    else if (o.t === 'create') create(o.name);
    else tag(o.name);
  };

  const onKey = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (isRedoKey(e)) {
      e.preventDefault();
      if (!e.repeat) redoLast();
    } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'z') {
      e.preventDefault();
      if (!e.repeat) undoLast();
    } else if (e.key === 'Enter') {
      e.preventDefault();
      // (Held down: it would go on to the next picture before you have seen it.)
      if (!e.repeat) choose(opts[hi]);
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      setHi((h) => Math.min(h + 1, Math.max(0, opts.length - 1)));
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      setHi((h) => Math.max(h - 1, 0));
    } else if (e.key === 'ArrowRight' && !text) {
      e.preventDefault();
      setIndex((i) => Math.min(i + 1, Math.max(0, (queue?.length ?? 1) - 1)));
    } else if (e.key === 'ArrowLeft' && !text) {
      e.preventDefault();
      setIndex((i) => Math.max(0, i - 1));
    } else if (e.key === 'Delete' && !text) {
      e.preventDefault();
      if (!e.repeat) trash();
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      if (text) setText('');
      else props.onClose(changed.current);
    }
  };

  const total = queue?.length ?? 0;
  const byId = new Map(folders.map((f) => [f.id, f]));
  return (
    <div className="qsort" role="dialog" aria-modal="false" aria-label="Quick sort" ref={rootRef}>
      <div className="qsort-head">
        <b>Quick sort · {only?.name ?? (props.source ? `“${props.source.name}”` : NO_FOLDER)}</b>
        {!only && (
          <label className="check">
            <input type="checkbox" checked={withSub} onChange={(e) => setWithSub(e.target.checked)} /> Also sort what's in subfolders
          </label>
        )}
        <span className="faint">{queue ? (total ? `${Math.min(index + 1, total)} of ${count(total)}` : 'Nothing left') : 'Loading…'} · {plural(sorted, 'item')} sorted</span>
        <button type="button" className="btn btn-sm" style={{ marginLeft: 'auto' }} onClick={() => props.onClose(changed.current)}>Done</button>
      </div>
      <div className="qsort-chips">
        {suggest.map((s) => byId.get(s.folder) && (
          <button key={`s${s.folder}`} type="button" className="qchip suggest" onClick={() => send(s.folder, byId.get(s.folder)!.name)}
            title="A face in it looks like this person">
            <FaceIcon size={13} />
            {`Looks like ${byId.get(s.folder)!.name}`}
          </button>
        ))}
        {frequent.filter((f) => !suggest.some((s) => s.folder === f.id)).map((f) => (
          <button key={f.id} type="button" className="qchip" title={pathOf(f)} onClick={() => send(f.id, f.name)}>
            <FolderIcon size={13} /> {f.name}
          </button>
        ))}
        {!frequent.length && !suggest.length && <span className="faint">Folders you send things to most will appear here.</span>}
      </div>
      <div className="qsort-search">
        <input ref={input} className="input" value={text} autoFocus aria-label="Folder to send it to" autoComplete="off" spellCheck={false}
          placeholder="Type a folder name and press Enter · #tag to tag it"
          onChange={(e) => setText(e.target.value)} onKeyDown={onKey} />
        {opts.length > 0 && (
          <div className="menu qsort-results" role="listbox">
            {opts.map((o, k) => (
              <button key={o.t === 'folder' ? o.f.id : o.t} type="button" role="option" aria-selected={k === hi}
                className={`menu-item${k === hi ? ' on' : ''}`} onMouseDown={(e) => { e.preventDefault(); choose(o); }}>
                {o.t === 'folder' ? <><FolderIcon size={13} /> {o.f.name}<span className="hint">{o.f.path.map((c) => c.name).join(' › ') || 'main folder'}{k === hi ? ' · Enter' : ''}</span></>
                  : o.t === 'create' ? <>+ Create folder “{o.name}” and move here</>
                  : <><TagIcon size={13} /> Tag it #{o.name}</>}
              </button>
            ))}
          </div>
        )}
      </div>
      <div className="qsort-stage">
        {!queue ? <span className="spinner" />
          : !cur ? <div className="dropzone"><b>All sorted</b><span className="muted">{only ? 'That was the last one.' : 'Nothing left in this folder.'}</span></div>
          : cur.kind === 'video' ? <video key={cur.id} ref={emptyWhenGone} src={mediaUrl(cur.id)} autoPlay loop muted playsInline />
          : cur.kind === 'image' || cur.kind === 'gif' ? <img key={cur.id} src={mediaUrl(cur.id)} alt={cur.name} />
          : <img key={cur.id} src={thumbUrl(cur.id)} alt={cur.name} />}
        {cur && <div className="qsort-name ellipsis">{cur.name}</div>}
        {note && <div className="qsort-note" role="status">{note}</div>}
      </div>
      <div className="qsort-keys faint">
        <span>Enter send</span><span>↑ ↓ pick</span><span>← → skip / back</span>
        <button type="button" className="link" onClick={trash}><TrashIcon size={12} /> Delete = trash</button>
        <span>Ctrl+Z undo, Ctrl+Y again</span><span>#tag tags it</span><span>Esc close</span>
      </div>
    </div>
  );
}
