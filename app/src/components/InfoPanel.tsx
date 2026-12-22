// The viewer's info panel (I, or the ⓘ button): what is known about the item
// on screen — name, size, shape, length, dates, folder, tags, its note,
// favourite and how often it comes up. The last four can be changed right here.

import { getSwitch, setSwitch } from '../switches';
import { useEffect, useRef, useState, type ReactNode } from 'react';
import { api, type Item, type TagsOn } from '../api';
import { HOW_OFTEN, howOften } from '../howoften';
import { formatTime, type PlayItem } from '../media';
import { say } from '../messages';
import { dropTag } from '../tagactions';
import { errText } from '../text';
import { formatBytes } from '../theme';
import { pushUndo } from '../undo';
import { CloseIcon, HeartIcon } from './Icons';
import { NoteBox, TagBox } from './InfoFields';

const KIND: Record<string, string> = { image: 'Picture', gif: 'GIF', video: 'Video', text: 'Text', pdf: 'PDF', audio: 'Music', file: 'File' };

const when = (seconds: number | null | undefined) =>
  seconds ? new Date(seconds * 1000).toLocaleString(undefined, { day: 'numeric', month: 'long', year: 'numeric', hour: '2-digit', minute: '2-digit' }) : '';

/** Remembered between viewers (a small viewer choice, nothing about the files). */
const OPEN_KEY = 'viewerInfoOpen';
export function infoPanelWasOpen(): boolean {
  try {
    return getSwitch(OPEN_KEY) === '1';
  } catch {
    return false;
  }
}
export function rememberInfoPanel(open: boolean) {
  try {
    setSwitch(OPEN_KEY, open ? '1' : '0');
  } catch {
    /* not remembered: fine */
  }
}

export function InfoPanel(props: {
  item: PlayItem;
  /** The picture's or video's size as drawn (when the item doesn't know it). */
  natural: { w: number; h: number } | null;
  /** Videos: their length as the player found it (seconds). */
  playedSeconds: number;
  /** Where it is (e.g. its folder, as a link). */
  folder?: ReactNode;
  /** Bumped after an undo or another change, so the panel reads the item again. */
  reload: number;
  onClose: () => void;
  /** What can be changed here (left out: it only shows). Each of them can be undone with Ctrl+Z. */
  edit?: {
    onFavourite: () => void;
    onWeight: (w: number) => void;
    /** Tags or the note changed. */
    onChanged: () => void;
    /** ← / → in the empty tag box. */
    onStep: (dir: 1 | -1) => void;
    onUndo: () => void;
    onRedo: () => void;
    /** Something is being typed here: the slideshow waits, so it doesn't end up at the next picture. */
    onTyping: (on: boolean) => void;
  };
}) {
  const { item, edit } = props;
  const [read, setFull] = useState<Item | null>(null);
  const [readTags, setTags] = useState<{ id: number; tags: TagsOn } | null>(null);
  useEffect(() => {
    if (item.itemId == null) return;
    const id = item.itemId;
    let live = true;
    api.getItem(id).then((it) => live && it && setFull(it)).catch(() => {});
    api.tagsOfItems([id]).then((tags) => live && setTags({ id, tags })).catch(() => {});
    return () => {
      live = false;
    };
  }, [item.itemId, props.reload]);
  // (What was read for the item before never shows for this one.)
  const full = read?.id === item.itemId ? read : null;
  const tags = readTags?.id === item.itemId ? readTags.tags : null;

  // Which box has the keyboard. A press anywhere else gives it back to the viewer (its keys work again).
  const panel = useRef<HTMLElement>(null);
  const typing = useRef(edit?.onTyping);
  typing.current = edit?.onTyping;
  const isBox = (e: unknown) => e instanceof HTMLElement && e.matches('input, textarea, select') && !!panel.current?.contains(e);
  useEffect(() => typing.current?.(isBox(document.activeElement)), [item.itemId]);
  useEffect(() => {
    const away = (e: PointerEvent) => {
      if (isBox(document.activeElement) && !panel.current?.contains(e.target as Node)) (document.activeElement as HTMLElement).blur();
    };
    window.addEventListener('pointerdown', away, true);
    return () => {
      window.removeEventListener('pointerdown', away, true);
      typing.current?.(false);
    };
  }, []);

  const w = item.width ?? full?.width ?? props.natural?.w ?? null;
  const h = item.height ?? full?.height ?? props.natural?.h ?? null;
  const ms = item.durationMs ?? full?.durationMs ?? (props.playedSeconds > 0 ? props.playedSeconds * 1000 : null);
  const taken = full?.takenAt ?? item.date ?? null;
  const added = full?.importedAt ?? (item.itemId != null ? item.added : null);
  const inVault = item.itemId != null;
  // The viewer's own copy is newer (a click on the heart shows at once).
  const fav = item.favourite;
  const weight = item.weight ?? full?.weight ?? 1;
  const rows: [string, ReactNode][] = [
    ['Type', [KIND[item.kind] ?? item.kind, full?.ext ? full.ext.toUpperCase() : ''].filter(Boolean).join(' · ')],
    ['Size', formatBytes(full?.size ?? item.size ?? null)],
    ['Dimensions', w && h ? `${w} × ${h}` : ''],
    ['Length', (item.kind === 'video' || item.kind === 'gif' || item.kind === 'audio') && ms ? formatTime(ms) : ''],
    ['Taken', when(taken)],
    ['Added', inVault ? when(added) : ''],
    ['Folder', inVault ? props.folder ?? null : null],
    ['Viewed', full ? (full.views === 1 ? 'once' : `${full.views} times`) : ''],
  ];

  return (
    <aside className="info-panel" ref={panel} aria-label="Info" onPointerDown={(e) => e.stopPropagation()} onWheel={(e) => e.stopPropagation()}
      onFocus={(e) => edit?.onTyping(isBox(e.target))} onBlur={(e) => edit?.onTyping(isBox(e.relatedTarget))}>
      <div className="info-head">
        <h3 className="ellipsis" title={item.name}>{item.name}</h3>
        <button type="button" className="btn btn-icon btn-sm glass" aria-label="Close info (I)" title="Close info (I)" onClick={props.onClose}><CloseIcon size={12} /></button>
      </div>
      <dl className="info-list">
        {rows.filter(([, v]) => v != null && v !== '').map(([k, v]) => (
          <div key={k}>
            <dt>{k}</dt>
            <dd>{v}</dd>
          </div>
        ))}
        {inVault && (
          <>
            <div>
              <dt>Favourite</dt>
              <dd className={fav ? 'accent' : 'faint'}>
                {edit ? (
                  <button type="button" className="info-heart" aria-pressed={fav} title={fav ? 'Remove from favourites (F)' : 'Add to favourites (F)'} onClick={edit.onFavourite}>
                    <HeartIcon filled={fav} size={14} /> {fav ? 'Yes' : 'No'}
                  </button>
                ) : fav ? <><HeartIcon filled size={13} /> Yes</> : 'No'}
              </dd>
            </div>
            <div title="How often it comes up when the sort is “Random, some more often”">
              <dt>Comes up</dt>
              <dd>
                {edit ? (
                  <select className="input" aria-label="How often it comes up" value={weight} onChange={(e) => { edit.onWeight(Number(e.target.value)); e.currentTarget.blur(); }}
                    onKeyDown={(e) => {
                      // (Closed without a choice it still has the keyboard, and ← / → would change it.)
                      const dir = e.key === 'ArrowRight' ? 1 : e.key === 'ArrowLeft' ? -1 : 0;
                      if ((!dir && e.key !== 'Escape') || e.ctrlKey || e.altKey) return;
                      e.preventDefault();
                      e.currentTarget.blur();
                      if (dir) edit.onStep(dir);
                    }}>
                    {[...new Set([...HOW_OFTEN, weight])].sort((a, b) => a - b).map((w) => <option key={w} value={w}>{howOften(w)}</option>)}
                  </select>
                ) : howOften(weight)}
              </dd>
            </div>
          </>
        )}
      </dl>
      {inVault && (
        <section>
          <h4>Tags</h4>
          {!tags ? <p className="faint">…</p> : tags.own.length + tags.inherited.length === 0 ? !edit && <p className="faint">No tags</p> : (
            <div className="info-tags">
              {tags.own.map((t) => (
                <span key={t.name} className="chip">
                  {t.name}
                  {edit && (
                    <button type="button" aria-label={`Take “${t.name}” off`} title="Take it off" onClick={() => {
                      dropTag([item.itemId!], t.name, t.color, pushUndo).then(edit.onChanged, (e) => say(`Couldn't take the tag off: ${errText(e)}`, 'problem'));
                    }}><CloseIcon size={11} /></button>
                  )}
                </span>
              ))}
              {tags.inherited.map(([t, from]) => <span key={`${t}@${from}`} className="chip faint" title={`From the folder “${from}”`}>{t} <small>· {from}</small></span>)}
            </div>
          )}
          {edit && (
            <TagBox id={item.itemId!} has={new Set(tags?.own.map((t) => t.name.toLowerCase()))} onChanged={edit.onChanged} onStep={edit.onStep}
              onUndo={edit.onUndo} onRedo={edit.onRedo} />
          )}
        </section>
      )}
      {inVault && full && (
        <section>
          <h4>Note</h4>
          {edit ? <NoteBox key={full.id} id={full.id} name={item.name} note={full.note} onChanged={edit.onChanged} />
            : full.note ? <p className="info-note">{full.note}</p> : <p className="faint">No note</p>}
        </section>
      )}
    </aside>
  );
}
