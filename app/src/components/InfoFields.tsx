// The parts of the info panel you can type in: a tag to add, and the note. The panel stays open
// from one picture to the next, so each of them keeps to the item it was typed for.

import { useEffect, useRef, useState } from 'react';
import { api, type TagInfo } from '../api';
import { say } from '../messages';
import { putTags, splitTags, tagOptions } from '../tagactions';
import { errText } from '../text';
import { isRedoKey, pushUndo } from '../undo';
import { noteWithUndo } from '../vieweractions';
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
          else if (!text && z) props.onUndo();
          else if (!text && isRedoKey(e)) props.onRedo();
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

/** The note of one item (give it the item's id as `key`): saved when you leave the box, or go on to another item. */
export function NoteBox(props: { id: number; name: string; note: string | null; onChanged: () => void }) {
  const [v, setV] = useState(props.note ?? '');
  /** What the vault has. */
  const kept = useRef(props.note ?? '');
  const now = useRef(v);
  now.current = v;
  const same = () => now.current.trim() === kept.current.trim();
  const save = () => {
    if (same()) return;
    const text = now.current.trim();
    const was = kept.current;
    kept.current = text;
    noteWithUndo(props.id, props.name, text || null).then(props.onChanged, (e) => {
      kept.current = was;
      say(`Couldn't save the note on “${props.name}”: ${errText(e)}`, 'problem');
    });
  };
  const saveNow = useRef(save);
  saveNow.current = save;
  useEffect(() => () => saveNow.current(), []);
  // Changed elsewhere (an undo): shown, unless something new is typed here.
  useEffect(() => {
    if (!same()) return;
    kept.current = props.note ?? '';
    setV(props.note ?? '');
  }, [props.note]); // eslint-disable-line react-hooks/exhaustive-deps
  return (
    <textarea autoComplete="off" className="input info-note" value={v} rows={Math.min(8, Math.max(2, v.split('\n').length))} aria-label="Note"
      placeholder="Anything you want to remember about it (search finds it)" onChange={(e) => setV(e.target.value)} onBlur={save}
      onKeyDown={(e) => {
        if (e.key !== 'Escape' && !(e.key === 'Enter' && e.ctrlKey)) return;
        e.preventDefault();
        e.currentTarget.blur(); // (which saves it)
      }} />
  );
}
