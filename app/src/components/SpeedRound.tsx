// Speed round: pictures and GIFs flash by, one every second or so; press F
// (or the heart) for the ones you love. At the end: how many you picked, with
// "Undo all".

import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { setPlaying } from '../activity';
import { api } from '../api';
import { noteItemsChanged, type PlayItem } from '../media';
import { say } from '../messages';
import { isPhoneOriginal } from '../phoneoriginal';
import { errText } from '../text';
import { peekUndo, undoLast, type UndoEntry } from '../undo';
import { favouriteWithUndo } from '../vieweractions';
import { useHidden } from './gridmedia';
import { clampSpeed, SPEED_MAX, SPEED_MIN } from '../viewerlogic';
import { BackIcon, HeartIcon, NextIcon, PauseIcon, PlayIcon, PrevIcon } from './Icons';

/** A picture that never comes can't hold the round longer than this (ms). */
const LOAD_WAIT_MS = 10_000;

export function SpeedRound(props: { items: PlayItem[]; title: string; onClose: () => void }) {
  const list = useMemo(() => props.items.filter((i) => (i.kind === 'image' || i.kind === 'gif') && i.itemId != null && !isPhoneOriginal(i)), [props.items]);
  const [index, setIndex] = useState(0);
  const [seconds, setSeconds] = useState(1);
  const [paused, setPaused] = useState(false);
  const [done, setDone] = useState(false);
  const [bursts, setBursts] = useState<number[]>([]);
  // Favourited during this round (only those that weren't favourites before).
  const [added, setAdded] = useState<Set<number>>(new Set());
  const [favs, setFavs] = useState<Set<number>>(() => new Set(list.filter((i) => i.favourite).map((i) => i.itemId!)));
  const seen = useRef(new Set<number>());
  /** What Ctrl+Z would take back of this round, and the hearts still on their way. */
  const mine = useRef(new Map<UndoEntry, number>());
  const saving = useRef<Promise<void>>(Promise.resolve());
  const hidden = useHidden();
  /** The picture that has loaded: its time starts then (a big photo could be gone before it was seen). */
  const [loaded, setLoaded] = useState<string | null>(null);
  const [undone, setUndone] = useState(false);
  const cur = list[index] ?? null;

  useEffect(() => {
    if (cur?.itemId != null) seen.current.add(cur.itemId);
  }, [cur]);

  // Load the next few ahead so they show at once.
  useEffect(() => {
    const ahead = list.slice(index + 1, index + 4).map((i) => {
      const img = new Image();
      img.decoding = 'async';
      img.src = i.src;
      return img;
    });
    return () => ahead.forEach((img) => (img.src = ''));
  }, [index, list]);

  const here = !!cur && loaded === cur.key;
  useEffect(() => {
    if (done || paused || hidden || !cur) return;
    if (!here) {
      const t = setTimeout(() => setLoaded(cur.key), LOAD_WAIT_MS);
      return () => clearTimeout(t);
    }
    const t = setTimeout(() => {
      if (index + 1 >= list.length) setDone(true);
      else setIndex(index + 1);
    }, seconds * 1000);
    return () => clearTimeout(t);
  }, [index, seconds, paused, hidden, here, done, cur, list.length]);

  // Counts as playing for auto-lock while it runs.
  useEffect(() => {
    setPlaying('speed-round', !done && !paused && !hidden);
    return () => setPlaying('speed-round', false);
  }, [done, paused, hidden]);

  /** The heart of `id` is gone again. */
  const noHeart = useCallback((id: number) => {
    const without = (s: Set<number>) => new Set([...s].filter((x) => x !== id));
    setFavs(without);
    setAdded(without);
    list.forEach((i) => {
      if (i.itemId === id) i.favourite = false;
    });
  }, [list]);
  const favourite = useCallback(() => {
    if (!cur || cur.itemId == null || done) return;
    const it = cur;
    const id = cur.itemId;
    setBursts((b) => [...b, Date.now()]);
    if (favs.has(id)) return;
    setFavs((f) => new Set(f).add(id));
    setAdded((a) => new Set(a).add(id));
    cur.favourite = true;
    // Saved the same way as in the viewer: Ctrl+Z undoes it, and the library shows it.
    saving.current = saving.current.then(async () => {
      try {
        await favouriteWithUndo(it, true);
        const e = peekUndo();
        if (e) mine.current.set(e, id);
      } catch (e) {
        noHeart(id);
        say(`Couldn't make “${it.name}” a favourite: ${errText(e)}`, 'problem');
      }
    });
  }, [cur, done, favs, noHeart]);
  /** Ctrl+Z: the last heart of this round (never something done before it). False: there is none. */
  const undoOne = async (): Promise<boolean> => {
    await saving.current;
    const e = peekUndo();
    const id = e ? mine.current.get(e) : undefined;
    if (!e || id == null) return false;
    await undoLast();
    mine.current.delete(e);
    noHeart(id);
    return true;
  };

  const step = (d: number) => {
    setIndex((i) => Math.max(0, Math.min(list.length - 1, i + d)));
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.target as HTMLElement).closest('input, textarea, select')) return;
      const k = e.key.toLowerCase();
      if ((e.ctrlKey || e.metaKey) && !e.shiftKey && k === 'z') {
        e.preventDefault();
        if (!e.repeat && !undone) void undoOne().then((did) => did && say('Undone: that one is no longer a favourite', 'done'), (x) => say(`Couldn't undo: ${errText(x)}`, 'problem'));
        return;
      }
      if (done) {
        if (k === 'escape') {
          e.preventDefault();
          props.onClose();
        }
        return;
      }
      if (k === 'f' && !e.ctrlKey && !e.altKey && !e.metaKey) favourite();
      else if (k === ' ') {
        e.preventDefault();
        setPaused((p) => !p);
      } else if (k === 'arrowright') step(1);
      else if (k === 'arrowleft') step(-1);
      else if (k === '[') setSeconds((s) => clampSpeed(s - 0.25));
      else if (k === ']') setSeconds((s) => clampSpeed(s + 0.25));
      else if (k === 'escape' || k === 'backspace') setDone(true);
      else return;
      e.preventDefault();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

  useEffect(() => {
    if (!bursts.length) return;
    const t = setTimeout(() => setBursts((b) => b.filter((x) => Date.now() - x < 650)), 700);
    return () => clearTimeout(t);
  }, [bursts]);

  const undoAll = async () => {
    const left = new Set(added);
    try {
      await saving.current;
      // One by one from the top, so Ctrl+Z in the library later is about what came before the round.
      for (let e = peekUndo(); e && mine.current.has(e); e = peekUndo()) {
        const id = mine.current.get(e)!;
        await undoOne();
        left.delete(id);
      }
      if (left.size) await api.setFavourite([...left], false);
      left.forEach(noHeart);
      noteItemsChanged();
      setUndone(true);
    } catch (e) {
      say(`Couldn't undo all of them: ${errText(e)}`, 'problem');
    }
  };

  if (!list.length) {
    return (
      <div className="speed-round">
        <div className="speed-summary" role="dialog" aria-label="Speed round">
          <h2>Speed round</h2>
          <p className="muted">There are no pictures or GIFs here. Speed rounds skip videos, text and PDFs.</p>
          <button type="button" className="btn btn-primary" onClick={props.onClose}>Close</button>
        </div>
      </div>
    );
  }

  const isFav = cur?.itemId != null && favs.has(cur.itemId);
  return (
    <div className="speed-round">
      {cur && <img key={cur.key} className="speed-pic" src={cur.src} alt={cur.name} draggable={false}
        onLoad={() => setLoaded(cur.key)} onError={() => setLoaded(cur.key)} />}
      {bursts.map((b) => (
        <span key={b} className="heart-burst" aria-hidden="true"><HeartIcon filled size={120} /></span>
      ))}
      {!done && (
        <>
          <div className="speed-top">
            <button type="button" className="btn btn-icon btn-sm glass" aria-label="End the speed round" title="End (Esc)" onClick={() => setDone(true)}><BackIcon /></button>
            <span className="p-name">{props.title}</span>
            <span className="faint mono">{index + 1} / {list.length}</span>
            <span className="speed-count"><HeartIcon filled size={14} /> {added.size}</span>
          </div>
          <div className="speed-progress" aria-hidden="true">
            {!paused && !hidden && here && <span key={`${index}-${seconds}`} style={{ animationDuration: `${seconds}s` }} />}
          </div>
          <div className="speed-bar">
            <button type="button" className="pbtn lg" aria-label="Previous" title="Previous (←)" onClick={() => step(-1)}><PrevIcon /></button>
            <button type="button" className="pbtn lg" aria-label={paused ? 'Play' : 'Pause'} title={paused ? 'Play (Space)' : 'Pause (Space)'} onClick={() => setPaused((p) => !p)}>
              {paused ? <PlayIcon /> : <PauseIcon />}
            </button>
            <button type="button" className="pbtn lg" aria-label="Next" title="Next (→)" onClick={() => step(1)}><NextIcon /></button>
            <button type="button" className={`speed-heart${isFav ? ' on' : ''}`} aria-label="Favourite this one (F)" title="Favourite this one (F)" onClick={favourite}>
              <HeartIcon filled={isFav} size={26} />
            </button>
            <label className="speed-slider" title="Seconds per picture ([ and ])">
              <input type="range" min={SPEED_MIN} max={SPEED_MAX} step={0.25} value={seconds} aria-label="Seconds per picture"
                onChange={(e) => setSeconds(clampSpeed(Number(e.target.value)))} />
              <span className="mono">{seconds.toFixed(2).replace(/0$/, '')} s</span>
            </label>
          </div>
        </>
      )}
      {done && (
        <div className="speed-summary" role="dialog" aria-label="Speed round finished">
          <h2>Speed round done</h2>
          <p>
            You favourited <b>{added.size}</b> of {seen.current.size}{seen.current.size < list.length ? ` (of ${list.length} in all)` : ''}.
          </p>
          {undone && <p className="muted">Undone — those are no longer favourites.</p>}
          <div className="row" style={{ justifyContent: 'flex-end' }}>
            {added.size > 0 && !undone && <button type="button" className="btn" onClick={undoAll}>Undo all</button>}
            <button type="button" className="btn btn-primary" autoFocus onClick={props.onClose}>Close</button>
          </div>
        </div>
      )}
    </div>
  );
}
