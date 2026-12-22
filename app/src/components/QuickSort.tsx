// Quick sort: go through a folder one item at a time and send each one to
// another folder. The search box always has the focus: type part of a folder
// name and press Enter; Enter alone sends it to the same folder again. The last
// and most used folders have a number (Ctrl+1…9), suggestions (the person folder
// of a recognised face) are one click away. "#tag" tags instead.

import { count, errText, fold } from '../text';
import { tagsUsed } from '../tagactions';
import { NO_FOLDER } from '../words';
import { useEffect, useMemo, useRef, useState } from 'react';
import { onlyShown } from '../kinds';
import { api, mediaUrl, thumbUrl, type FolderCard, type Item } from '../api';
import { bringBack, moveHome } from '../back';
import { isRedoKey, peekUndo, plural, type Did, type UndoEntry } from '../undo';
import { FaceIcon, FolderIcon, TagIcon, TrashIcon } from './Icons';
import { useLayer } from '../keylayers';
import { emptyWhenGone } from '../videopool';


/** How many folders have a number (Ctrl+1…9). */
const KEYS = 9;
/** Enter with nothing typed sends the picture on: not one that has only just appeared (a double press). */
const SEEN_MS = 350;

type Done = { kind: 'move' | 'trash' | 'tag'; item: Item; index: number; label: string; step?: UndoEntry | null };

export function QuickSort(props: {
  source: FolderCard | null;
  /** Exactly these instead of a folder (what an import just brought), and what they are called. */
  only?: { ids: number[]; name: string };
  folders: FolderCard[];
  /** How often each folder was a destination (most-used buttons). */
  moveStats: Record<number, number>;
  /** The last folders things were moved to, newest first. */
  recent?: readonly number[];
  onMoved: (folder: number) => void;
  /** Record an undoable action (the library's Ctrl+Z history). */
  did: Did;
  /** Undo the last action; false when there was nothing to undo or it didn't work. */
  undo: () => Promise<boolean>;
  /** Do the last undone action again; false when that isn't possible. */
  redo: () => Promise<boolean>;
  /** Filled in while this is open: Undo and "Do it again" on the library's message must go through here (this list follows then). */
  steps?: { current: { undo: () => void; redo: () => void } | null };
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
    history.current.push({ ...d, step: peekUndo() });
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

  // The numbered folders: the last three used, then the most used. They keep their places (and keys) while this is
  // open; one that is used or made here and has no number yet gets the next free one, else the last one not used here.
  const [numbered, setNumbered] = useState<number[]>(() => {
    const ok = (id: number) => id !== sourceId && props.folders.some((f) => f.id === id);
    const last = (props.recent ?? []).filter(ok).slice(0, 3);
    const most = Object.entries(props.moveStats).map(([id, n]) => [Number(id), n] as const).filter(([id]) => ok(id) && !last.includes(id))
      .sort((a, b) => b[1] - a[1]).map(([id]) => id);
    return [...last, ...most].slice(0, KEYS);
  });
  const usedHere = useRef(new Set<number>());
  const giveNumber = (id: number) => {
    usedHere.current.add(id);
    const used = new Set(usedHere.current);
    setNumbered((list) => {
      if (list.includes(id)) return list;
      if (list.length < KEYS) return [...list, id];
      const out = [...list].reverse().find((x) => !used.has(x));
      return out == null ? list : list.map((x) => (x === out ? id : x));
    });
  };
  /** The folder the last one went to: Enter in the empty box is that one again. */
  const [again, setAgain] = useState<number | null>(null);
  /** When this picture showed up, or was tagged. */
  const shownAt = useRef(0);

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
    shownAt.current = performance.now();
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

  /** The one at `at` leaves: the next slides into its place; after the last one it goes on with those skipped. Returns what to say about that. */
  const advanceAfterRemove = (id: number, at: number): string => {
    const left = (queue?.length ?? 1) - 1;
    setQueue((qu) => (qu ? qu.filter((x) => x.id !== id) : qu));
    if (at < left || !left) return '';
    setIndex(0);
    return ` · that was the end: now the ${left === 1 ? 'one' : count(left)} you skipped`;
  };

  const move = async (folder: number, name: string) => {
    if (!cur) return;
    const item = cur;
    const at = index;
    await api.moveItems([item.id], folder);
    props.did(`Moved “${item.name}” to “${name}”`, () => moveHome(new Map([[item.folderId, [item.id]]])), () => api.moveItems([item.id], folder));
    props.onMoved(folder);
    giveNumber(folder);
    setAgain(folder);
    note1({ kind: 'move', item, index: at, label: name });
    changed.current = true;
    setSorted((n) => n + 1);
    setText('');
    setNote(`Sent to “${name}”${advanceAfterRemove(item.id, at)}`);
  };
  const send = (folder: number, name: string) => oneAtATime(() => move(folder, name));
  // A new folder is made beside the one being sorted (else as a main folder).
  const beside = props.source?.parentId ?? null;
  const create = (name: string) => oneAtATime(async () => {
    const id = await api.createFolder(beside, name);
    changed.current = true;
    setMade((m) => [...m, {
      id, parentId: beside, name, path: beside == null ? [] : props.source!.path, depth: beside == null ? 0 : props.source!.depth, items: 0, directItems: 0, subfolders: 0, cover: null, coverKind: null, tags: [],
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
    shownAt.current = performance.now();
    void tagsUsed([name]);
    setNote(real ? `Tagged #${name}` : `Already tagged #${name}`);
    setText('');
  });
  const trash = () => oneAtATime(async () => {
    if (!cur) return;
    const item = cur;
    const at = index;
    await api.deleteItems([item.id]);
    props.did(`Moved “${item.name}” to the trash`, () => bringBack([item.id]), () => api.deleteItems([item.id]));
    note1({ kind: 'trash', item, index: at, label: '' });
    changed.current = true;
    setSorted((n) => n + 1);
    setNote(`Moved to the trash${advanceAfterRemove(item.id, at)}`);
  });
  const undoLast = () => oneAtATime(async () => {
    const h = history.current[history.current.length - 1];
    if (!h) return;
    const top = peekUndo();
    if (top !== h.step) {
      // (An import that was started here ended, say: never undone in place of this one.)
      setNote(top ? `First comes “${top.label}”: undo that in the library` : 'That can’t be undone any more');
      return;
    }
    if (!(await props.undo())) {
      // (Given up for good: the next Ctrl+Z is about the one before it here, too.)
      if (peekUndo() !== top) history.current.pop();
      setNote('Couldn’t undo that');
      return;
    }
    history.current.pop();
    undone.current.push(h);
    if (h.kind === 'move') setAgain(null); // (It was perhaps the wrong folder.)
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
    h.step = peekUndo();
    history.current.push(h);
    if (h.kind === 'tag') setIndex(h.index);
    else {
      setIndex(h.index);
      advanceAfterRemove(h.item.id, h.index);
      setSorted((n) => n + 1);
    }
    setNote('Done again');
  });
  const { steps } = props;
  useEffect(() => {
    if (!steps) return;
    // (Nothing done here yet: the message is about something from before.)
    steps.current = {
      undo: () => void (history.current.length ? undoLast() : props.undo()),
      redo: () => void (undone.current.length ? redoLast() : props.redo()),
    };
    return () => {
      steps.current = null;
    };
  });
  const choose = (o: Opt | undefined) => {
    if (!o) return;
    if (o.t === 'folder') send(o.f.id, o.f.name);
    else if (o.t === 'create') create(o.name);
    else tag(o.name);
  };
  const byId = new Map(folders.map((f) => [f.id, f]));
  const sendTo = (id: number | null | undefined) => {
    const f = id == null ? undefined : byId.get(id);
    if (f) send(f.id, f.name);
  };
  const againName = again == null ? null : byId.get(again)?.name ?? null;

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
      if (e.repeat) return;
      if (text.trim()) choose(opts[hi]);
      else if (performance.now() - shownAt.current > SEEN_MS) sendTo(again);
    } else if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && /^Digit[1-9]$/.test(e.code)) {
      e.preventDefault();
      if (!e.repeat) sendTo(numbered[Number(e.code.slice(5)) - 1]);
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
  return (
    <div className="qsort" role="dialog" aria-modal="false" aria-label="Quick sort" ref={rootRef}>
      <div className="qsort-head">
        <b>Quick sort · {only?.name ?? (props.source ? `“${props.source.name}”` : NO_FOLDER)}</b>
        {!only && props.source && (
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
        {numbered.map((id, k) => byId.get(id) && (
          <button key={id} type="button" className="qchip" title={`${pathOf(byId.get(id)!)} (Ctrl+${k + 1})`} onClick={() => sendTo(id)}>
            <span className="kbd-sm">{k + 1}</span> {byId.get(id)!.name}
          </button>
        ))}
        {!numbered.length && !suggest.length && <span className="faint">Folders you send things to most will appear here.</span>}
      </div>
      <div className="qsort-search">
        <input ref={input} className="input" value={text} autoFocus aria-label="Folder to send it to" autoComplete="off" spellCheck={false}
          placeholder={againName ? `Enter: “${againName}” again · or type a folder name · #tag to tag it` : 'Type a folder name and press Enter · #tag to tag it'}
          onChange={(e) => setText(e.target.value)} onKeyDown={onKey} />
        {opts.length > 0 && (
          <div className="menu qsort-results" role="listbox">
            {opts.map((o, k) => (
              <button key={o.t === 'folder' ? o.f.id : o.t} type="button" role="option" aria-selected={k === hi}
                className={`menu-item${k === hi ? ' on' : ''}`} onMouseDown={(e) => { e.preventDefault(); choose(o); }}>
                {o.t === 'folder' ? <><FolderIcon size={13} /> {o.f.name}<span className="hint">{o.f.path.map((c) => c.name).join(' › ') || 'main folder'}{k === hi ? ' · Enter' : ''}</span></>
                  : o.t === 'create' ? <>+ Create folder “{o.name}” and move here{beside != null && byId.get(beside) && <span className="hint">in {pathOf(byId.get(beside)!)}</span>}</>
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
        <span>Enter send (nothing typed: same folder again)</span><span>Ctrl+1…9 the numbered folders</span><span>↑ ↓ pick</span><span>← → skip / back</span>
        <button type="button" className="link" onClick={trash}><TrashIcon size={12} /> Delete = trash</button>
        <span>Ctrl+Z undo, Ctrl+Y again</span><span>#tag tags it</span><span>Esc close</span>
      </div>
    </div>
  );
}
