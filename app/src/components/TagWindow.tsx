// The tag window (T): the tags the chosen things have, on how many of them, and the tags you use
// most. A click puts one on or takes it off; typing finds one or makes a new one.

import { useEffect, useRef, useState } from 'react';
import { api, type FolderCard, type TagInfo, type TagsOn } from '../api';
import { dropFolderTag, dropTag, putFolderTags, putTags, recentTags, splitTags, tagOptions } from '../tagactions';
import { count, errText } from '../text';
import { isRedoKey, peekRedo, peekUndo, plural, useRedoTop, useUndoTop, type Did } from '../undo';
import { Modal } from './Dialogs';
import { CloseIcon, PlusIcon } from './Icons';

const Dot = ({ color }: { color: string | null }) => (color ? <i className="tag-dot" style={{ background: color }} aria-hidden /> : null);

export function TagWindow(props: {
  /** Items, or a folder (as it is now: its tags show). */
  ids?: number[];
  /** One item: its name. */
  name?: string;
  folder?: FolderCard;
  did: Did;
  /** The tags changed: the screen behind follows. */
  onChanged: () => void;
  /** Ctrl+Z / Ctrl+Y here, for what was done in this window. */
  onUndo?: () => void;
  onRedo?: () => void;
  onClose: () => void;
}) {
  const { ids, folder } = props;
  // (Kept: with a filter on, the item can leave the page behind while its tags are still being chosen.)
  const [name] = useState(props.name);
  const [on, setOn] = useState<TagsOn | null>(null);
  const [all, setAll] = useState<TagInfo[] | null>(null);
  const [recent, setRecent] = useState<string[]>([]);
  const [text, setText] = useState('');
  const [hi, setHi] = useState(0);
  const [err, setErr] = useState<string | null>(null);
  const opened = useRef(Date.now());
  const box = useRef<HTMLInputElement>(null);
  const asked = useRef(0);

  const load = async () => {
    const mine = ++asked.current;
    try {
      const [tags, last, has] = await Promise.all([api.tagList(), recentTags(), ids ? api.tagsOfItems(ids) : null]);
      if (mine !== asked.current) return;
      setAll(tags);
      setRecent(last);
      if (has) setOn(has);
    } catch (e) {
      if (mine === asked.current) setErr(errText(e));
    }
  };
  // Looked at again after an undo too (Ctrl+Z here, or "Undo" on the message).
  const undoTop = useUndoTop();
  const redoTop = useRedoTop();
  useEffect(() => {
    void load();
    return () => {
      asked.current += 1;
    };
  }, [ids, folder?.tags, undoTop, redoTop]); // eslint-disable-line react-hooks/exhaustive-deps

  const colorOf = (t: string) => all?.find((x) => x.name.toLowerCase() === t.toLowerCase())?.color ?? null;
  const total = folder ? 1 : on?.total ?? 0;
  const own = folder ? folder.tags.map((name) => ({ name, color: colorOf(name), items: 1 })) : on?.own ?? [];
  const onAll = new Set(own.filter((t) => t.items >= total).map((t) => t.name.toLowerCase()));
  const some = new Set(own.map((t) => t.name.toLowerCase()));

  const list = splitTags(text);
  const options = tagOptions(all ?? [], text, onAll);
  const picked = Math.min(hi, Math.max(0, options.length - 1));
  // Nothing typed: the ones used last, then the ones used most (not what is shown above already).
  const known = new Map((all ?? []).map((t) => [t.name.toLowerCase(), t]));
  const last = recent.map((t) => known.get(t.toLowerCase())).filter((t): t is TagInfo => !!t && !some.has(t.name.toLowerCase())).slice(0, 6);
  const most = [...known.values()].filter((t) => !some.has(t.name.toLowerCase()) && !last.includes(t))
    .sort((a, b) => b.items + b.folders - a.items - a.folders).slice(0, 10);

  const run = async (fn: () => Promise<unknown>) => {
    setErr(null);
    try {
      await fn();
      props.onChanged();
    } catch (e) {
      setErr(errText(e));
    }
    void load();
    box.current?.focus();
  };
  const add = (tags: string[]) => {
    setText('');
    setHi(0);
    return run(() => (folder ? putFolderTags(folder, tags, props.did) : putTags(ids ?? [], tags, props.did)));
  };
  const drop = (t: string) => run(() => (folder ? dropFolderTag(folder, t, colorOf(t), props.did) : dropTag(ids ?? [], t, colorOf(t), props.did)));
  const enter = () => {
    if (list.length > 1) void add(list);
    else if (options[picked]) void add([options[picked].name]);
    else if (list.length) setText(''); // (they have it already)
    else props.onClose();
  };

  const title = folder ? `Tags of the folder “${folder.name}”` : ids && ids.length > 1 ? `Tags of ${plural(ids.length, 'item')}` : name ? `Tags of “${name}”` : 'Tags';
  const chip = (t: TagInfo) => (
    <button type="button" key={t.name} className="chip dashed" title={`Put “${t.name}” on ${total === 1 ? 'it' : 'all of them'}`} onClick={() => void add([t.name])}>
      <Dot color={t.color} />{t.name}
    </button>
  );
  return (
    <Modal title={title} onClose={props.onClose} onKey={(e) => {
      const z = (e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === 'z';
      if (text || (!z && !isRedoKey(e))) return false;
      // Only what was done since this window opened.
      const top = z ? peekUndo() : peekRedo();
      if (top && top.at >= opened.current && !e.repeat) (z ? props.onUndo : props.onRedo)?.();
      return true;
    }}>
      <div className="row tagwin-has" role="group" aria-label="Tags they have">
        {!folder && !on ? <span className="faint">…</span> : !own.length && <span className="faint">No tags yet.</span>}
        {own.map((t) => (t.items >= total ? (
          <button type="button" key={t.name} className="chip accent" title={`Take “${t.name}” off`} aria-label={`Take “${t.name}” off`} onClick={() => void drop(t.name)}>
            <Dot color={t.color} />{t.name} <CloseIcon size={11} />
          </button>
        ) : (
          <span key={t.name} className="chip dashed part">
            <button type="button" title={`Put “${t.name}” on the other ${count(total - t.items)} too`} onClick={() => void add([t.name])}>
              <Dot color={t.color} />{t.name} <small>{count(t.items)} of {count(total)}</small>
            </button>
            <button type="button" aria-label={`Take “${t.name}” off`} title={`Take “${t.name}” off these ${count(t.items)}`} onClick={() => void drop(t.name)}><CloseIcon size={11} /></button>
          </span>
        )))}
      </div>
      {folder && <span className="faint" style={{ fontSize: 12 }}>Everything inside this folder, and in the folders inside it, counts as tagged.</span>}
      {!!on?.inherited.length && (
        <div className="faint" style={{ fontSize: 13 }}>
          From folders: {on.inherited.map(([t, f, n]) => `${t} (“${f}”${n < on.total ? `, ${count(n)} of them` : ''})`).join(' · ')}
        </div>
      )}
      <input ref={box} type="search" className="input" value={text} autoFocus autoComplete="off" spellCheck={false} aria-label="Add a tag"
        placeholder="Type a tag…" onChange={(e) => { setText(e.target.value); setHi(0); }}
        onKeyDown={(e) => {
          if (e.key === 'Enter') {
            e.preventDefault();
            if (!e.repeat) enter();
          } else if ((e.key === 'ArrowDown' || e.key === 'ArrowUp') && options.length) {
            e.preventDefault();
            setHi((picked + (e.key === 'ArrowDown' ? 1 : options.length - 1)) % options.length);
          }
        }} />
      <div className="tagwin-more">
        {list.length > 1 ? (
          <button type="button" className="chip accent" onClick={() => void add(list)}><PlusIcon size={11} /> {list.join(', ')} <small>Enter</small></button>
        ) : list.length ? (
          options.length ? options.map((o, k) => (
            <button type="button" key={`${o.fresh ? 'new' : 'has'}:${o.name}`} className={`chip ${k === picked ? 'accent' : 'dashed'}`} onClick={() => void add([o.name])}>
              {o.fresh ? <><PlusIcon size={11} /> New tag “{o.name}”</> : <><Dot color={colorOf(o.name)} />{o.name}</>}{k === picked && <small>Enter</small>}
            </button>
          )) : <span className="faint">{total === 1 ? 'It has' : 'They all have'} that tag already.</span>
        ) : (
          <>
            {last.length > 0 && <div className="row"><span className="faint tagwin-head">Used last</span>{last.map(chip)}</div>}
            {most.length > 0 && <div className="row"><span className="faint tagwin-head">Used most</span>{most.map(chip)}</div>}
          </>
        )}
      </div>
      {err && <div className="error" role="alert">{err}</div>}
      <div className="row" style={{ justifyContent: 'flex-end' }}>
        <button type="button" className="btn" onClick={props.onClose}>Done</button>
      </div>
    </Modal>
  );
}
