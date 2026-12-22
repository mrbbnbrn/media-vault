// The search box over all settings (top of the list of pages) and what it finds:
// ↑ / ↓ and Enter, or a click, go to the setting and mark it for a moment.

import { useEffect, useRef, useState } from 'react';
import { api } from '../api';
import type { SettingsPage } from '../settingslink';
import { findSettings, needsRows, needsSecond, plainTitle, settingThere, type SettingEntry, type VaultNow } from '../settingssearch';
import { loadSizes, spaceRows } from './FreeSpace';
import { SearchIcon } from './Icons';

export function SettingsSearchBox({ q, setQ, onKey }: { q: string; setQ: (q: string) => void; onKey: (e: React.KeyboardEvent) => void }) {
  const box = useRef<HTMLInputElement>(null);
  useEffect(() => {
    const find = (e: KeyboardEvent) => {
      if (!(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey || e.key.toLowerCase() !== 'f' || document.querySelector('[aria-modal="true"]')) return;
      e.preventDefault();
      box.current?.focus();
      box.current?.select();
    };
    window.addEventListener('keydown', find);
    return () => window.removeEventListener('keydown', find);
  }, []);
  return (
    <label className="settings-search" title="Search all settings (Ctrl+F)">
      <SearchIcon size={15} />
      <input ref={box} type="search" className="input" placeholder="Search settings" aria-label="Search settings" autoComplete="off" spellCheck={false}
        value={q} onChange={(e) => setQ(e.target.value)} onKeyDown={onKey} />
    </label>
  );
}

/** What was found, and the keys for it (they come from the search box). */
export function useSettingsSearch(q: string, setQ: (q: string) => void, pageName: (p: SettingsPage) => string, onPick: (e: SettingEntry) => void, vault: Omit<VaultNow, 'rows' | 'second'>) {
  const all = findSettings(q, pageName);
  // Which rows "Free up space" has now: looked up once, when one of them is found.
  const [rows, setRows] = useState<VaultNow['rows']>(null);
  const look = needsRows(all);
  useEffect(() => {
    if (!look) return;
    let live = true;
    void loadSizes().then(({ sizes }) => {
      if (!live) return;
      const titles = spaceRows(sizes, true).map((r) => plainTitle(r.title));
      setRows(new Set([...titles, ...(sizes.storage && sizes.storage.looseObjects > 0 ? ['Tidy storage'] : [])]));
    });
    return () => {
      live = false;
    };
  }, [look]);
  // And whether there is a second copy, when one of its settings is found.
  const [second, setSecond] = useState<VaultNow['second']>(null);
  const lookSecond = needsSecond(all);
  useEffect(() => {
    if (!lookSecond) return;
    let live = true;
    void api.secondStatus().then((s) => live && setSecond(!!s?.copy), () => {});
    return () => {
      live = false;
    };
  }, [lookSecond]);
  const hits = all.filter((e) => settingThere(e, { ...vault, rows, second }));
  const [at, setAt] = useState(0);
  useEffect(() => setAt(0), [q]);
  const onKey = (e: React.KeyboardEvent) => {
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      setAt((i) => Math.max(0, Math.min(hits.length - 1, i + (e.key === 'ArrowDown' ? 1 : -1))));
    } else if (e.key === 'Enter' && hits[at]) {
      e.preventDefault();
      onPick(hits[at]);
    } else if (e.key === 'Escape' && q) {
      e.preventDefault();
      setQ('');
    } else if (e.key === 'Escape') (e.target as HTMLElement).blur();
  };
  const list = (
    <section className="section settings-hits" aria-label="Settings found">
      {hits.length === 0 && <p className="muted" style={{ margin: 0 }}>No setting has “{q.trim()}” in its name or explanation.</p>}
      {hits.map((h, i) => (
        <button key={`${h.page}|${h.in3d ? '3d' : ''}|${h.title}|${i}`} type="button" className={`settings-hit${i === at ? ' on' : ''}`} onClick={() => onPick(h)}>
          <span className="row-between"><b>{h.title}</b><span className="faint">{pageName(h.page)}{h.in3d ? ' → 3D settings' : ''}</span></span>
          {h.text && <span className="muted">{h.text}</span>}
        </button>
      ))}
    </section>
  );
  return { onKey, list };
}
