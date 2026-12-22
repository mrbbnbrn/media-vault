// Smaller dialogs and cards the library opens: an archive's
// password, the after-import summary, and choosing a folder cover.

import { count, errText } from '../../text';
import { useCallback, useEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { api, mediaUrl, thumbUrl, type DropSummary, type FolderCard, type ImportReport, type Item, type Kind } from '../../api';
import { Modal } from '../../components/Dialogs';
import { moveArrived, showArrived, sortArrived, tagArrived, trashArrived } from '../../arrived';
import { say } from '../../messages';
import { endJob } from '../../jobs';
import { plural } from '../../undo';
import { nameWords } from '../../searches';
import { formatBytes } from '../../theme';
import { emptyWhenGone } from '../../videopool';
import { NO_FOLDER } from '../../words';

const COVER_PAGE = 600;

/** Asks for the passwords of locked archives. One password is tried on all of them; those it doesn't open are asked for again. */
export function ArchivePasswordDialog(props: {
  summary: DropSummary;
  onClose: () => void;
  /** Import with these (by the archive's path); an archive left out has none. */
  onImport: (passwords: Record<string, string>) => Promise<void>;
}) {
  const [pw, setPw] = useState('');
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [known, setKnown] = useState<Record<string, string>>({});
  const locked = props.summary.archives.filter((a) => a.needsPassword && !(a.path in known));
  // A .zip can be added as it is; a .7z is only imported with its password.
  const zips = locked.filter((a) => a.zip);
  const run = async (what: () => Promise<void>) => {
    setBusy(true);
    setErr(null);
    try {
      await what();
    } catch (x) {
      setErr(errText(x));
    } finally {
      setBusy(false);
    }
  };
  const go = async (with_: Record<string, string>) => {
    await props.onImport(with_);
    props.onClose();
  };
  const leave = () => {
    if (busy) return;
    if (zips.length) void run(() => go(known));
    else props.onClose();
  };
  return (
    <Modal title="Archive password" onClose={leave}>
      <p className="muted" style={{ margin: 0, fontSize: 14, lineHeight: 1.6 }}>
        {locked.length === 1 ? `“${locked[0].name}” is` : `${locked.length} archives are`} password-protected.
        Files are decrypted in memory and go straight into the vault — nothing is extracted to disk.
        The password is not saved.
      </p>
      <ul className="faint" style={{ margin: 0, paddingLeft: 18, fontSize: 13 }}>
        {props.summary.archives.map((a) => (
          <li key={a.path}>{a.name}{a.parts > 1 ? ` (${a.parts} parts)` : ''}{a.path in known ? ' — opened' : ''}{a.error ? ` — ${a.error}` : ''}</li>
        ))}
      </ul>
      <form className="stack" onSubmit={(e) => {
        e.preventDefault();
        void run(async () => {
          const now = { ...known };
          let why: unknown = null;
          for (const a of locked) await api.checkArchivePassword(a.path, pw).then(() => { now[a.path] = pw; }, (x) => { why = x; });
          const left = locked.filter((a) => !(a.path in now));
          if (!left.length) return go(now);
          setKnown(now);
          if (left.length === locked.length) throw why;
          setPw('');
          setErr(`That one doesn’t open ${left.length === 1 ? `“${left[0].name}”` : `${left.length} of them`}. Type the other password.`);
        });
      }}>
        <div className="field">
          <label htmlFor="arch-pw">Password{locked.length > 1 ? ' (tried on all of them)' : ''}</label>
          <input autoComplete="off" id="arch-pw" className="input" type="password" value={pw} autoFocus onChange={(e) => setPw(e.target.value)} />
        </div>
        {err && <div className="error" role="alert">{err}</div>}
        <div className="row" style={{ justifyContent: 'flex-end' }}>
          <button type="button" className="btn" disabled={busy} title={zips.length ? 'Without the password it goes into the vault as one closed .zip file' : undefined} onClick={leave}>
            {!zips.length ? 'Cancel' : zips.length === 1 ? 'Add the .zip as it is' : 'Add the .zip files as they are'}
          </button>
          <button type="submit" className="btn btn-primary" disabled={!pw || busy}>{busy ? 'Checking…' : 'Import'}</button>
        </div>
      </form>
    </Modal>
  );
}

/** "230 of these are already in other folders (4.1 GB)": keep them as copies that take no space, or take the new ones out again. */
function Elsewhere({ pairs, bytes }: { pairs: [number, number][]; bytes: number }) {
  const [now, setNow] = useState<'ask' | 'busy' | 'done'>('ask');
  const [text, setText] = useState('');
  const n = pairs.length;
  const run = async (what: () => Promise<string>) => {
    setNow('busy');
    try {
      setText(await what());
      setNow('done');
    } catch (e) {
      say(errText(e), 'problem');
      setNow('ask');
    }
  };
  const keep = () => run(async () => {
    try {
      const r = await api.storeItemsOnce(pairs.map(([fresh, there]) => [there, fresh]));
      return r.items ? `${plural(r.items, 'copy takes', 'copies take')} no space of ${r.items === 1 ? 'its' : 'their'} own: ${formatBytes(r.bytes)} freed.${r.stopped ? ' Then it was stopped.' : ''}` : 'Nothing was changed.';
    } finally {
      // (A moment later: its last progress message may come after the answer.)
      setTimeout(() => endJob('once'), 300);
    }
  });
  const remove = () => run(async () => {
    await trashArrived(pairs.map(([fresh]) => fresh));
    return `${plural(n, 'new one is', 'new ones are')} in the trash. The ones in the other folders stay.`;
  });
  if (now === 'done') return <div className="muted" style={{ fontSize: 13, marginTop: 6 }}>{text}</div>;
  return (
    <div className="stack" style={{ gap: 6, marginTop: 6, fontSize: 13 }}>
      <span>{count(n)} of these {n === 1 ? 'is' : 'are'} already in other folders ({formatBytes(bytes)}).</span>
      <div className="row" style={{ gap: 8, flexWrap: 'wrap' }}>
        <button type="button" className="btn btn-sm" disabled={now === 'busy'} title="They stay in both folders, and their files are stored once" onClick={keep}>{now === 'busy' ? 'Working…' : 'Keep them as copies that take no space'}</button>
        <button type="button" className="btn btn-sm" disabled={now === 'busy'} title="To the trash (Ctrl+Z brings them back)" onClick={remove}>Remove the new ones</button>
      </div>
    </div>
  );
}

/** What an import did, and what next: look at the new things, tag them, sort them into folders. */
export function ImportSummary({ r, where, onClose }: {
  r: ImportReport;
  /** The folder they all went to (null: none, or several). */
  where: string | null;
  onClose: () => void;
}) {
  const ids = r.ids ?? [];
  const [more, setMore] = useState(false);
  const [which, setWhich] = useState(false);
  const had = r.duplicateNames ?? [];
  return (
    <div className="icard">
      <div className="row-between">
        <b>{r.cancelled ? 'Import cancelled' : 'Import finished'}</b>
        <button type="button" className="link" onClick={onClose}>Dismiss</button>
      </div>
      <div style={{ fontSize: 13, lineHeight: 1.6 }}>
        {count(r.imported)} imported{where ? ` into “${where}”` : (r.folders ?? 0) > 1 ? ` into ${count(r.folders!)} folders` : r.folders === 1 && r.folder == null ? ` into “${NO_FOLDER}”` : ''} ({formatBytes(r.bytes)} in {Math.max(1, Math.round(r.seconds))} s)
        {r.duplicates > 0 && <> · {r.duplicates} already in that folder{had.length > 0 && <> (<button type="button" className="link" aria-expanded={which} onClick={() => setWhich((x) => !x)}>{which ? 'hide' : 'which?'}</button>)</>}</>}
        {r.skippedCount > 0 && <> · {r.skippedCount} system files (like Thumbs.db) skipped</>}
      </div>
      {which && (
        <div className="faint" style={{ fontSize: 12, lineHeight: 1.5, overflowWrap: 'anywhere' }}>
          {had.join(', ')}{r.duplicates > had.length && ` and ${(r.duplicates - had.length).toLocaleString()} more`}
        </div>
      )}
      {r.failed.length > 0 && (
        <div className="error" style={{ flexDirection: 'column', gap: 4 }}>
          {(more ? r.failed : r.failed.slice(0, 3)).map(([n, why], i) => <span key={i}>{n}: {why}</span>)}
          {r.failed.length > 3 && !more && <button type="button" className="link" onClick={() => setMore(true)}>Show all {r.failed.length}</button>}
        </div>
      )}
      {(r.notes ?? []).slice(0, 3).map(([n, what], i) => <div key={i} className="muted" style={{ fontSize: 13, overflowWrap: 'anywhere' }}>“{n}” was {what}.</div>)}
      {!!r.elsewhere?.length && <Elsewhere pairs={r.elsewhere} bytes={r.elsewhereBytes ?? 0} />}
      {ids.length > 0 && (
        <div className="row" style={{ gap: 8, marginTop: 8, flexWrap: 'wrap' }}>
          <button type="button" className="btn btn-sm btn-primary" onClick={() => { onClose(); showArrived(ids); }}>Show {ids.length === 1 ? 'it' : 'them'}</button>
          <button type="button" className="btn btn-sm" onClick={() => tagArrived(ids)}>Tag {ids.length === 1 ? 'it' : 'them'}…</button>
          <button type="button" className="btn btn-sm" title="All of them into another folder" onClick={() => moveArrived(ids)}>Move {ids.length === 1 ? 'it' : 'them'} to…</button>
          <button type="button" className="btn btn-sm" title="Go through them one by one and send each to a folder" onClick={() => sortArrived(ids)}>Quick sort…</button>
        </div>
      )}
    </div>
  );
}

/** Where "Choose cover…" looks: this folder, the person's photos anywhere, or the whole library. */
export type CoverSource = 'here' | 'person' | 'all';

export function CoverPicker(props: { folder: FolderCard; onClose: () => void; onPicked: (id: number | null) => Promise<void> }) {
  const f = props.folder;
  // A person folder opens on that person's photos (they may live anywhere, or the folder may be empty).
  const [source, setSource] = useState<CoverSource>(f.person ? 'person' : 'here');
  const [q, setQ] = useState('');
  const [favs, setFavs] = useState(false);
  const [items, setItems] = useState<Item[] | null>(null);
  const [limit, setLimit] = useState(COVER_PAGE);
  const [err, setErr] = useState<string | null>(null);
  /** The picture being looked at big (an index into the list), or null. */
  const [big, setBig] = useState<number | null>(null);
  useEffect(() => {
    let alive = true;
    setItems(null);
    setBig(null);
    setLimit(COVER_PAGE);
    const media: Kind[] = ['image', 'gif', 'video'];
    const words = nameWords(q);
    const t = setTimeout(() => {
      const filter = source === 'here' ? { folder: f.id, recursive: true }
        : source === 'person' ? { people: [f.id], kinds: media }
        : { kinds: media, names: words.length ? words : undefined, favouritesOnly: favs || undefined };
      api.queryItems(filter).then((x) => alive && setItems(x)).catch((e) => alive && setErr(String(e)));
    }, source === 'all' && words.length ? 250 : 0);
    return () => {
      alive = false;
      clearTimeout(t);
    };
  }, [source, q, favs, f.id]);
  const pick = async (id: number | null) => {
    try {
      await props.onPicked(id);
      props.onClose();
    } catch (e) {
      setErr(errText(e));
    }
  };
  const shown = items?.slice(0, limit) ?? [];
  const cur = big != null ? shown[big] : undefined;
  // Looking at one big: ←/→ step through, Enter uses it (Esc goes back to the list, see Modal's close below).
  useEffect(() => {
    if (big == null) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') {
        e.preventDefault();
        e.stopPropagation();
        const n = shown.length;
        if (n) setBig((i) => (i == null ? i : (i + (e.key === 'ArrowRight' ? 1 : n - 1)) % n));
      } else if (e.key === 'Enter' && cur) {
        e.preventDefault();
        e.stopPropagation();
        pick(cur.id);
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }); // eslint-disable-line react-hooks/exhaustive-deps
  const closeRef = useRef<() => void>(() => {});
  closeRef.current = () => (big != null ? setBig(null) : props.onClose());
  const close = useCallback(() => closeRef.current(), []);
  const tabs: [CoverSource, string][] = [
    ['here', 'In this folder'],
    ...(f.person ? [['person', `Photos of ${f.name}`] as [CoverSource, string]] : []),
    ['all', 'Whole library'],
  ];
  return (
    <Modal title={`Cover for “${f.name}”`} onClose={close} wide>
      <div className="row" style={{ gap: 8, flexWrap: 'wrap' }}>
        <div role="tablist" aria-label="Where to choose from" className="seg">
          {tabs.map(([k, label]) => (
            <button key={k} type="button" role="tab" aria-selected={source === k} className={source === k ? 'on' : ''} onClick={() => setSource(k)}>{label}</button>
          ))}
        </div>
        {source === 'all' && (
          <>
            <input autoComplete="off" className="input" style={{ flex: 1, minWidth: 160 }} placeholder="Search by name…" value={q} onChange={(e) => setQ(e.target.value)} aria-label="Search by name" />
            <label className="check"><input type="checkbox" checked={favs} onChange={(e) => setFavs(e.target.checked)} /> Favourites only</label>
          </>
        )}
      </div>
      <p className="faint" style={{ margin: 0, fontSize: 13 }}>
        {source === 'person' ? `Every picture, GIF and video where ${f.name} is recognised, wherever it is. ` : source === 'all' ? 'Any picture, GIF or video in the vault. ' : 'Pictures, GIFs and videos in this folder (and its subfolders). '}
        Click one to look at it big (←/→ to go through them), or <b>Use</b> to pick it straight away. The cover doesn't have to be inside the folder.
      </p>
      {err && <div className="error">{err}</div>}
      {cur ? (
        <div className="cover-big">
          <div className="cover-big-media">
            {cur.kind === 'video' ? <video key={cur.id} ref={emptyWhenGone} src={mediaUrl(cur.id)} autoPlay muted loop playsInline controls />
              : cur.kind === 'image' || cur.kind === 'gif' ? <img key={cur.id} src={mediaUrl(cur.id)} alt={cur.name} />
              : <img key={cur.id} src={thumbUrl(cur.id)} alt={cur.name} />}
          </div>
          <div className="row" style={{ gap: 8 }}>
            <button type="button" className="btn" onClick={() => setBig(null)}>← Back to the list</button>
            <button type="button" className="btn ghost" aria-label="Previous" onClick={() => setBig((i) => (i == null ? i : (i + shown.length - 1) % shown.length))}>‹</button>
            <span className="faint" style={{ fontSize: 12 }}>{(big ?? 0) + 1} of {count(shown.length)} · {cur.name}</span>
            <button type="button" className="btn ghost" aria-label="Next" onClick={() => setBig((i) => (i == null ? i : (i + 1) % shown.length))}>›</button>
            <button type="button" className="btn btn-primary" style={{ marginLeft: 'auto' }} onClick={() => pick(cur.id)}>Use as cover</button>
          </div>
        </div>
      ) : (
        <div className="cover-grid">
          {source === 'here' && (
            <button type="button" className={`cover-pick${f.cover == null ? ' on' : ''}`} onClick={() => pick(null)}>
              <span className="tile-msg">Automatic<br />(first picture)</span>
            </button>
          )}
          {shown.map((it, i) => (
            <div key={it.id} className={`cover-pick${f.cover === it.id ? ' on' : ''}${it.kind === 'pdf' || it.kind === 'text' ? ' doc' : ''}`} title={it.name}
              role="button" tabIndex={0} onClick={() => setBig(i)} onKeyDown={(e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); setBig(i); } }}>
              {it.thumb === 'ok' ? <img src={thumbUrl(it.id)} alt={it.name} loading="lazy" /> : <span className="tile-msg">{it.name}</span>}
              {it.kind !== 'image' && <span className="badge">{it.kind === 'video' ? 'VIDEO' : it.kind.toUpperCase()}</span>}
              <button type="button" className="btn btn-sm cover-use" onClick={(e) => { e.stopPropagation(); pick(it.id); }}>Use</button>
            </div>
          ))}
          {!items && <span className="faint">Loading…</span>}
          {items && !items.length && <span className="faint">{source === 'person' ? `No photos of ${f.name} found yet.` : 'Nothing here.'}</span>}
        </div>
      )}
      <div className="row" style={{ justifyContent: 'flex-end', gap: 8 }}>
        {!cur && items && items.length > limit && (
          <button type="button" className="btn" style={{ marginRight: 'auto' }} onClick={() => setLimit((n) => n + COVER_PAGE)}>
            Show more ({count(items.length - limit)} left)
          </button>
        )}
        <button type="button" className="btn" onClick={props.onClose}>Close</button>
      </div>
    </Modal>
  );
}

/**
 * A folder card's video or GIF cover shown whole while hovered: at the same
 * scale as on the card, growing in the direction that was cut off, kept
 * inside the window (like "Show the whole video on hover" in the grid).
 */
export function WholeCover(props: { id: number; kind: 'video' | 'gif' }) {
  const anchor = useRef<HTMLSpanElement>(null);
  const [nat, setNat] = useState<{ w: number; h: number } | null>(null);
  const [box, setBox] = useState<{ left: number; top: number; w: number; h: number } | null>(null);
  useEffect(() => {
    const card = anchor.current?.parentElement;
    if (!card || !nat) return;
    const r = card.getBoundingClientRect();
    const sc = Math.max(r.width / nat.w, r.height / nat.h);
    const w = nat.w * sc;
    const h = nat.h * sc;
    if (w <= r.width + 2 && h <= r.height + 2) return setBox(null);
    const left = Math.max(4, Math.min(window.innerWidth - 4 - w, r.left + (r.width - w) / 2));
    const top = Math.max(40, Math.min(window.innerHeight - 4 - h, r.top + (r.height - h) / 2));
    setBox({ left, top, w, h });
  }, [nat]);
  const media = props.kind === 'video'
    ? <video ref={emptyWhenGone} src={mediaUrl(props.id)} autoPlay muted loop playsInline crossOrigin="anonymous" onLoadedMetadata={(e) => setNat({ w: e.currentTarget.videoWidth, h: e.currentTarget.videoHeight })} />
    : <img src={mediaUrl(props.id)} alt="" draggable={false} onLoad={(e) => setNat({ w: e.currentTarget.naturalWidth, h: e.currentTarget.naturalHeight })} />;
  return (
    <span ref={anchor} className="whole-anchor" aria-hidden="true">
      {createPortal(
        <div className="whole-pop whole-card" style={box ? { left: box.left, top: box.top, width: box.w, height: box.h } : { left: -9999, top: 0, width: 10, height: 10, opacity: 0 }}>{media}</div>,
        document.body,
      )}
    </span>
  );
}
