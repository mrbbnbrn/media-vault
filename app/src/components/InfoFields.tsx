// The parts of the info panel you can type in: a tag to add, and the note. The panel stays open
// from one picture to the next, so each of them keeps to the item it was typed for.

import { useEffect, useRef, useState } from 'react';
import { api, type TagInfo } from '../api';
import { say } from '../messages';
import { putTags, splitTags, tagOptions } from '../tagactions';
import { errText } from '../text';
import { isRedoKey, pushUndo } from '../undo';
import { noteChanged } from '../vieweractions';
import { onVaultClosed } from '../vaultclosed';
import { beforeLock } from '../locking';
import { PlusIcon } from './Icons';

/** "Add a tag": Enter adds the marked one; while it is empty ← / → still go to the previous / next item. */
export function TagBox(props: {
  id: number;
  /** The tags it has (lower case): not offered. */
  has: ReadonlySet<string>;
  onChanged: () => void;
  onStep: (dir: 1 | -1) => void;
  onUndo: () => void;
  onRedo: () => void;
}) {
  const [text, setText] = useState('');
  const [hi, setHi] = useState(0);
  const [all, setAll] = useState<TagInfo[]>([]);
  // What was being typed was for the item before.
  useEffect(() => setText(''), [props.id]);
  const list = splitTags(text);
  const options = tagOptions(all, text, props.has).slice(0, 6);
  const picked = Math.min(hi, Math.max(0, options.length - 1));
  const add = (tags: string[]) => {
    setText('');
    setHi(0);
    if (!tags.length) return;
    putTags([props.id], tags, pushUndo).then(props.onChanged, (e) => say(`Couldn't add the tag: ${errText(e)}`, 'problem'));
  };
  return (
    <>
      <input className="input info-tag" value={text} autoComplete="off" spellCheck={false} aria-label="Add a tag" placeholder="Add a tag…"
        onFocus={() => { api.tagList().then(setAll).catch(() => {}); }}
        onChange={(e) => { setText(e.target.value); setHi(0); }}
        onKeyDown={(e) => {
          const k = e.key;
          const z = (e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && k.toLowerCase() === 'z';
          if (k === 'Enter') {
            if (!e.repeat) add(list.length > 1 ? list : options[picked] ? [options[picked].name] : []);
          } else if (k === 'Escape') {
            if (text) setText('');
            else e.currentTarget.blur();
          } else if ((k === 'ArrowDown' || k === 'ArrowUp') && options.length) setHi((picked + (k === 'ArrowDown' ? 1 : options.length - 1)) % options.length);
          else if ((k === 'ArrowLeft' || k === 'ArrowRight') && !text && !e.ctrlKey && !e.altKey) props.onStep(k === 'ArrowRight' ? 1 : -1);
          else if (!text && (z || isRedoKey(e))) {
            if (!e.repeat) (z ? props.onUndo : props.onRedo)();
          }
          else return;
          e.preventDefault();
        }} />
      {options.length > 0 && (
        <div className="info-tags">
          {options.map((o, k) => (
            // (Pressed without taking the keyboard from the box.)
            <button type="button" key={`${o.fresh ? 'new' : 'has'}:${o.name}`} className={`chip ${k === picked ? 'accent' : 'dashed'}`}
              onMouseDown={(e) => e.preventDefault()} onClick={() => add([o.name])}>
              {o.fresh ? <><PlusIcon size={11} /> New tag “{o.name}”</> : o.name}{k === picked && <small>Enter</small>}
            </button>
          ))}
        </div>
      )}
    </>
  );
}

/** Saved this long after the last key (ms): the vault may lock by itself at any moment, and then it is too late. */
const SAVE_AFTER = 1000;
/** Counts closed vaults: a box from before has nothing to save or to say any more. */
let closed = 0;
onVaultClosed(() => { closed += 1; });

/**
 * The note of one item (give it the item's id as `key`): saved shortly after you stop typing. Leaving the box,
 * or going on to another item, saves the rest and makes it one step for Ctrl+Z.
 */
export function NoteBox(props: { id: number; name: string; note: string | null; onChanged: () => void }) {
  const [v, setV] = useState(props.note ?? '');
  /** What the vault has (or is being sent), and what it had before you began: Ctrl+Z goes back to that. */
  const kept = useRef((props.note ?? '').trim());
  const before = useRef(kept.current);
  const now = useRef(v);
  now.current = v;
  const vault = useRef(closed);
  const over = () => vault.current !== closed;
  const same = () => now.current.trim() === kept.current;
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  /** One at a time, so an older text never arrives last. */
  const sending = useRef<Promise<unknown> | null>(null);
  const send = (text: string) => {
    const was = kept.current;
    kept.current = text;
    const put = () => api.setNote(false, props.id, text || null);
    const p: Promise<unknown> = sending.current ? sending.current.catch(() => {}).then(put) : put();
    sending.current = p;
    p.catch(() => {
      if (kept.current === text) kept.current = was;
    }).finally(() => {
      if (sending.current === p) sending.current = null;
    });
    return p;
  };
  /** (One that fails is tried again, and said, when you leave the box.) */
  const saveSoFar = () => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = null;
    if (!over() && !same()) send(now.current.trim()).catch(() => {});
  };
  const leave = () => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = null;
    const text = now.current.trim();
    const was = before.current;
    if (over() || (same() && text === was)) return;
    before.current = text;
    (same() ? sending.current ?? Promise.resolve() : send(text)).then(() => {
      if (over()) return;
      if (text !== was) noteChanged(props.id, props.name, was || null, text || null);
      props.onChanged();
    }, (e) => {
      before.current = was;
      if (!over()) say(`Couldn't save the note on “${props.name}”: ${errText(e)}`, 'problem');
    });
  };
  const acts = useRef({ saveSoFar, leave });
  acts.current = { saveSoFar, leave };
  useEffect(() => {
    const off = beforeLock(() => acts.current.saveSoFar());
    return () => {
      off();
      acts.current.leave();
    };
  }, []);
  // Changed elsewhere (an undo): shown, unless something new is typed here.
  useEffect(() => {
    const there = (props.note ?? '').trim();
    if (!same() || there === kept.current) return;
    kept.current = before.current = there;
    setV(props.note ?? '');
  }, [props.note]); // eslint-disable-line react-hooks/exhaustive-deps
  return (
    <textarea autoComplete="off" className="input info-note" value={v} rows={Math.min(8, Math.max(2, v.split('\n').length))} aria-label="Note"
      placeholder="Anything you want to remember about it (search finds it)" onBlur={leave}
      onChange={(e) => {
        setV(e.target.value);
        if (timer.current) clearTimeout(timer.current);
        timer.current = setTimeout(() => acts.current.saveSoFar(), SAVE_AFTER);
      }}
      onKeyDown={(e) => {
        if (e.key !== 'Escape' && !(e.key === 'Enter' && e.ctrlKey)) return;
        e.preventDefault();
        e.currentTarget.blur(); // (which saves it)
      }} />
  );
}
