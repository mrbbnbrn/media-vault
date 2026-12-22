// Today's pick: one weighted-random item shown after unlocking, once a day.
// The same item all day (it comes from the date), so nothing needs saving
// except "already shown today", in the vault's own library.

import { useEffect, useState } from 'react';
import { api, thumbUrl, type Item } from '../api';
import { HeartIcon, PlayIcon } from './Icons';
import { useAppConfig } from '../prefs';
import { oldSwitch } from '../switches';

/** Local day number (changes at local midnight). */
export function localDay(d = new Date()): number {
  return Math.floor((d.getTime() - d.getTimezoneOffset() * 60_000) / 86_400_000);
}

const SHOWN = 'todays-pick-shown';
/** Where builds up to 120 kept it: in the web engine's store. */
const oldKey = (vault: string) => `mv.todaysPick.${vault}`;

export function useTodaysPick(vault: string): [Item | null, () => void] {
  const [item, setItem] = useState<Item | null>(null);
  // Settings → Appearance can turn it off.
  const on = useAppConfig()?.todaysPick !== false;
  useEffect(() => {
    if (!on) {
      setItem(null);
      return;
    }
    const day = localDay();
    let live = true;
    const t = setTimeout(async () => {
      const shown = (await api.uiGet(SHOWN).catch(() => null)) ?? oldSwitch(oldKey(vault));
      if (!live || shown === String(day)) return;
      const it = await api.todaysPick(day).catch(() => null);
      if (live && it) setItem(it);
    }, 600);
    return () => {
      live = false;
      clearTimeout(t);
    };
  }, [vault, on]);
  const dismiss = () => {
    api.uiSet(SHOWN, String(localDay())).catch(() => {});
    setItem(null);
  };
  return [item, dismiss];
}

export function TodaysPickCard(props: { item: Item; onOpen: () => void; onClose: () => void }) {
  const it = props.item;
  return (
    <div className="pick-card" role="dialog" aria-label="Today's pick">
      <button type="button" className="pick-img" onClick={props.onOpen} aria-label={`Open ${it.name}`}>
        {it.thumb === 'ok' && <img src={thumbUrl(it.id)} alt="" />}
        <span className="pick-play"><PlayIcon size={20} /></span>
      </button>
      <div className="pick-meta">
        <span className="faint" style={{ fontSize: 12 }}>Today's pick</span>
        <b className="ellipsis">{it.name}</b>
        <span className="faint" style={{ fontSize: 12 }}>
          {it.favourite && <><HeartIcon filled size={11} /> </>}
          {new Date(it.takenAt * 1000).toLocaleDateString()}
        </span>
      </div>
      <div className="row" style={{ gap: 6 }}>
        <button type="button" className="btn btn-sm btn-primary" onClick={props.onOpen}>Open</button>
        <button type="button" className="btn btn-sm" onClick={props.onClose}>Later</button>
      </div>
    </div>
  );
}
