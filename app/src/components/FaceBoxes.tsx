// Boxes around found faces, drawn over the picture in the viewer. Known people
// get a teal box with their name (click: everything of that person); unknown
// faces an amber dashed box "Who is it?" (click: say who it is); poor faces
// (too small, blurry or turned, only when asked for) a dim dotted box
// "Poor face" that works like an unknown one. Middle-click
// opens the person in a new tab behind this one, Ctrl+middle-click marks a
// face "not important", right-click has everything else.

import { errText } from '../text';
import { useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { api, type FaceBox, type FacesAccepted, type FolderCard } from '../api';
import { onFacesPutBack, sayAboutFaces, undoable } from '../facesaid';
import { onFoldersChanged } from '../folderbus';
import { CLEARLY, foldName, homeOfPeople, unsureNote, whoList } from '../peoplelogic';
import type { Box } from '../flip';
import { ConfirmDialog, ContextMenu, PromptDialog } from './Dialogs';
import { faceKind } from '../poorfaces';
import { knownFolders, onFolderList } from '../folderstore';
import { onVaultClosed } from '../vaultclosed';
import './poorfaces.css';

// Person folder names, loaded once and shared by every viewer.
let people: Promise<FolderCard[]> | null = null;
const forgetPeople = () => {
  people = null;
};
onVaultClosed(forgetPeople);
// Someone named, renamed or made a person folder meanwhile: the names are worked out again.
onFolderList(forgetPeople);
export function personFolders(fresh = false): Promise<FolderCard[]> {
  if (!people || fresh) {
    people = (fresh ? api.folders() : knownFolders()).then((f) => f.filter((x) => x.person).sort((a, b) => a.name.localeCompare(b.name)));
    people.catch(() => {
      people = null;
    });
  }
  return people;
}
onFoldersChanged(forgetPeople);

/** What a face's right-click menu and the picture's menu can do with faces. */
export interface FaceTools {
  /** The "not important" faces are shown too (dimmed). */
  showHidden: boolean;
  setShowHidden: (on: boolean) => void;
  /** Forget every face in this picture and look again. */
  reset: () => void;
  /** Poor faces (too small, blurry or turned) are shown too (dimmed). */
  showPoor?: boolean;
  setShowPoor?: (on: boolean) => void;
}

/** Takes a face's name off (so it isn't suggested for them again) and hides
 *  it: "not important". A hidden one is shown again. */
async function toggleImportant(f: FaceBox): Promise<string> {
  if (f.hidden) {
    await sayAboutFaces([f.id], 'Shown a face again', () => api.facesHide([f.id], false));
    return 'Important again';
  }
  await sayAboutFaces([f.id], 'Hid a face (not important)', async () => {
    if (f.person != null) await api.facesReject([f.id], f.person);
    await api.facesHide([f.id], true);
  });
  return 'Hidden: not important';
}

export function FaceLayer(props: {
  faces: FaceBox[];
  /** Where the picture is drawn, in the stage's own pixels. */
  rect: Box;
  onShowPerson?: (folderId: number) => void;
  /** Opens a person in a new tab behind this one (middle-click). */
  onOpenPerson?: (folderId: number) => void;
  /** A face was named: load the boxes again. */
  onChanged: () => void;
  onMessage: (text: string) => void;
  /** "Who is it?" is open (shown faces must stay while you answer). */
  onAsking?: (asking: boolean) => void;
  tools?: FaceTools;
}) {
  const [names, setNames] = useState<Map<number, string>>(new Map());
  const [ask, setAsk] = useState<{ face: FaceBox; left: number; top: number } | null>(null);
  const [menu, setMenu] = useState<{ face: FaceBox; x: number; y: number } | null>(null);
  // Pointing at a box or answering "Who is it?" keeps the boxes on screen.
  const [over, setOver] = useState(false);
  const onAsking = props.onAsking;
  const holding = ask != null || menu != null || over;
  useEffect(() => {
    onAsking?.(holding);
  }, [holding, onAsking]);
  useEffect(() => () => onAsking?.(false), [onAsking]);
  // Ctrl+Z put a face back as it was: draw the boxes again.
  const changed = useRef(props.onChanged);
  changed.current = props.onChanged;
  useEffect(() => onFacesPutBack(() => changed.current()), []);
  useEffect(() => {
    let alive = true;
    personFolders().then((f) => alive && setNames(new Map(f.map((x) => [x.id, x.name])))).catch(() => {});
    return () => {
      alive = false;
    };
  }, [props.faces]);

  const nameOf = (f: FaceBox) => (f.person != null ? names.get(f.person) ?? 'Someone you know' : null);
  const important = async (f: FaceBox) => {
    try {
      props.onMessage(await toggleImportant(f));
      props.onChanged();
    } catch (e) {
      props.onMessage(`Couldn't change it: ${errText(e)}`);
    }
  };
  const openBehind = (f: FaceBox) => {
    const name = nameOf(f);
    if (f.person == null || !name) {
      props.onMessage('Say who this is first');
      return;
    }
    if (!props.onOpenPerson) return;
    props.onOpenPerson(f.person);
    props.onMessage(`Opened ${name} in a new tab`);
  };
  const askAbout = (f: FaceBox, el: Element) => {
    const b = el.getBoundingClientRect();
    setAsk({ face: f, left: b.left, top: b.bottom + 6 });
  };
  const boxEls = useRef(new Map<number, HTMLElement>());

  const r = props.rect;
  const mf = menu?.face;
  const mname = mf ? nameOf(mf) : null;
  return (
    <div className="face-layer">
      {props.faces.map((f) => {
        const known = f.person != null;
        const kind = faceKind(f);
        const left = r.left + f.x * r.width;
        const top = r.top + f.y * r.height;
        const name = kind === 'hidden' ? 'Not important' : kind === 'poor' ? 'Poor face' : known ? nameOf(f)! : 'Who is it?';
        const hint = kind === 'hidden'
          ? 'Not important · Ctrl+middle-click: important again'
          : kind === 'poor'
            ? "Poor face: too small, blurry or turned away, so it isn't used to learn anyone · click to say who it is · right-click: more"
            : known
              ? `${name} · double-click: see all · middle-click: new tab · right-click: more`
              : 'Who is it? · click to say · right-click: more';
        return (
          <button key={f.id} type="button" className={`face-box ${kind === 'hidden' ? 'hidden-face' : kind === 'poor' ? 'poor-face' : known ? 'known' : 'unknown'}`}
            ref={(el) => {
              if (el) boxEls.current.set(f.id, el);
              else boxEls.current.delete(f.id);
            }}
            style={{ left, top, width: f.w * r.width, height: f.h * r.height }}
            title={hint} aria-label={hint}
            onPointerDown={(e) => e.stopPropagation()}
            // No auto-scroll circle on middle-click.
            onMouseDown={(e) => {
              if (e.button === 1) {
                e.preventDefault();
                e.stopPropagation();
              }
            }}
            onAuxClick={(e) => {
              if (e.button !== 1) return;
              e.preventDefault();
              e.stopPropagation();
              if (e.ctrlKey || e.metaKey) important(f);
              else if (!f.hidden) openBehind(f);
            }}
            onContextMenu={(e) => {
              e.preventDefault();
              e.stopPropagation();
              setAsk(null);
              setMenu({ face: f, x: e.clientX, y: e.clientY });
            }}
            onPointerEnter={() => setOver(true)} onPointerLeave={() => setOver(false)}
            onClick={(e) => {
              e.stopPropagation();
              askAbout(f, e.currentTarget);
            }}
            onDoubleClick={(e) => {
              e.stopPropagation();
              if (!known || f.hidden) return;
              setAsk(null);
              props.onShowPerson?.(f.person!);
            }}>
            <span className="face-tag">{name}</span>
          </button>
        );
      })}
      {menu && mf && createPortal(
        <div onPointerDown={(e) => e.stopPropagation()} onMouseDown={(e) => e.stopPropagation()} onContextMenu={(e) => { e.preventDefault(); e.stopPropagation(); }}>
          <ContextMenu x={menu.x} y={menu.y} title={mf.hidden ? 'Not important face' : mname ?? (faceKind(mf) === 'poor' ? 'Poor face' : 'Unknown face')} onClose={() => setMenu(null)} items={[
            ...(mf.person != null && mname && !mf.hidden ? [
              { label: `See everything of ${mname}`, hint: 'double-click', onSelect: () => { setMenu(null); props.onShowPerson?.(mf.person!); } },
              ...(props.onOpenPerson ? [{ label: `Open ${mname} in a new tab`, hint: 'middle-click', onSelect: () => { setMenu(null); openBehind(mf); } }] : []),
            ] : []),
            ...(!mf.hidden ? [{
              label: mname ? 'Change who this is…' : 'Say who this is…', hint: 'click', sepBefore: mf.person != null,
              onSelect: () => {
                const el = boxEls.current.get(mf.id);
                setMenu(null);
                if (el) askAbout(mf, el);
              },
            }] : []),
            ...(mname && !mf.hidden ? [{
              label: `This isn't ${mname}`,
              onSelect: async () => {
                setMenu(null);
                try {
                  await sayAboutFaces([mf.id], `Not ${mname}`, () => api.facesReject([mf.id], mf.person!));
                  props.onMessage(`Not ${mname} any more`);
                  props.onChanged();
                } catch (e) {
                  props.onMessage(`Couldn't change it: ${errText(e)}`);
                }
              },
            }] : []),
            { label: mf.hidden ? 'Important after all' : 'Not important', hint: 'Ctrl+middle-click', onSelect: () => { setMenu(null); important(mf); } },
            ...(props.tools ? [
              { label: "Show 'not important' faces too", checked: props.tools.showHidden, sepBefore: true, onSelect: () => { setMenu(null); props.tools!.setShowHidden(!props.tools!.showHidden); } },
              ...(props.tools.setShowPoor ? [{ label: 'Show poor faces too', hint: 'small, blurry, turned', checked: !!props.tools.showPoor, onSelect: () => { setMenu(null); props.tools!.setShowPoor!(!props.tools!.showPoor); } }] : []),
              { label: 'Reset faces in this picture and scan again…', onSelect: () => { setMenu(null); props.tools!.reset(); } },
            ] : []),
          ]} />
        </div>,
        document.body,
      )}
      {ask && (
        <WhoIsIt face={ask.face} left={ask.left} top={ask.top}
          current={ask.face.person != null ? { id: ask.face.person, name: names.get(ask.face.person) ?? 'Someone you know' } : null}
          onShowPerson={props.onShowPerson ? (id) => { setAsk(null); props.onShowPerson!(id); } : undefined}
          onClose={() => { setAsk(null); setOver(false); }}
          onDone={(msg) => {
            setAsk(null);
            props.onMessage(msg);
            props.onChanged();
          }} />
      )}
    </div>
  );
}

/** A found group named in one go: `not` are the faces you unticked in it, `seen` the ticked ones you looked at (the app learns from those too). */
export interface NamedGroup { faceIds: number[]; what: string; not?: number[]; seen?: number[] }

/** A new person with these faces (any name they had is replaced). Undo: the faces are as before and the new folder goes to the trash. */
export async function newPerson(name: string, faceIds: number[], group?: NamedGroup, parent: number | null = null): Promise<FacesAccepted> {
  const not = group?.not ?? [];
  const was = await api.facesSaid([...faceIds, ...not]);
  const made = await undoable(`Made the person “${name}”`, async () => {
    const m = await api.facesNewPerson(name, parent, faceIds, !!group, group?.seen);
    if (not.length) await api.facesReject(not, m.folder);
    return m;
  }, async (m) => {
    await api.facesPutBack(was);
    await api.deleteFolder(m.folder);
  });
  return made.accepted;
}

/** These faces are the person whose folder is there already (it becomes a person folder if it wasn't one). */
export async function folderAsPerson(f: Pick<FolderCard, 'id' | 'name' | 'person'>, faceIds: number[], group?: NamedGroup): Promise<FacesAccepted> {
  const not = group?.not ?? [];
  const was = await api.facesSaid([...faceIds, ...not]);
  const back = async () => {
    await api.facesPutBack(was);
    if (!f.person) await api.setPersonFolder(f.id, false);
  };
  return undoable(`Named ${group?.what ?? 'a face'} ${f.name}`, async () => {
    if (!f.person) await api.setPersonFolder(f.id, true);
    try {
      const a = await api.facesAccept(faceIds, f.id, group && (group.seen ?? []));
      if (not.length) await api.facesReject(not, f.id);
      return a;
    } catch (e) {
      await back().catch(() => {});
      throw e;
    }
  }, back);
}

/** The folder with this name in `parent` (null = the top level), compared as the library does (A = a, but not Ä = ä). */
export function folderCalled<T extends Pick<FolderCard, 'name' | 'parentId'>>(folders: T[], name: string, parent: number | null = null): T | undefined {
  const low = (x: string) => x.trim().replace(/[A-Z]/g, (c) => c.toLowerCase());
  return folders.find((f) => (f.parentId ?? null) === parent && low(f.name) === low(name));
}

/** "Who is this?" for one face, or a group of the same face: people most like it first, a new person, or not important. */
export function WhoIsIt(props: {
  face: FaceBox; left: number; top: number; onClose: () => void; onDone: (msg: string, failed?: boolean) => void;
  /** A whole group ("Person 3 · 312 photos"): every one of its faces is named at once; `face` is one of them. */
  group?: NamedGroup;
  /** The face already has a name: the box offers to change or remove it. */
  current?: { id: number; name: string } | null;
  onShowPerson?: (folderId: number) => void;
}) {
  const [list, setList] = useState<FolderCard[] | null>(null);
  // How likely each person is (the face matcher's guess), most likely first.
  const [likely, setLikely] = useState<Map<number, number>>(new Map());
  const [q, setQ] = useState('');
  const [busy, setBusy] = useState(false);
  const [naming, setNaming] = useState(false);
  /** "New person" with the name of a folder that is there: use that one? */
  const [taken, setTaken] = useState<FolderCard | null>(null);
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    personFolders().then(setList).catch(() => setList([]));
    let alive = true;
    api.facesMatches(props.face.id).then((m) => alive && setLikely(new Map(m))).catch(() => {});
    return () => {
      alive = false;
    };
  }, [props.face.id]);
  useEffect(() => {
    const close = (e: MouseEvent) => {
      if (!naming && !taken && !ref.current?.contains(e.target as Node)) props.onClose();
    };
    window.addEventListener('mousedown', close, true);
    return () => window.removeEventListener('mousedown', close, true);
  }, [naming, taken]); // eslint-disable-line react-hooks/exhaustive-deps
  const shown = useMemo(() => whoList((list ?? []).filter((f) => f.id !== props.current?.id), q, likely), [list, q, props.current?.id, likely]);
  // A name nobody has: "New person X" is the last row.
  const typed = q.trim();
  const fresh = list !== null && typed !== '' && !list.some((f) => foldName(f.name) === foldName(typed));
  const rows = shown.length + (fresh ? 1 : 0);
  // The highlighted row (Enter takes it): the top one. With nothing typed and nobody it clearly
  // looks like, none is until ↓ is pressed: Enter must never name somebody at random.
  const [moved, setMoved] = useState<number | null>(null);
  useEffect(() => setMoved(null), [q]);
  const top = rows > 0 && (typed !== '' || (shown.length > 0 && (likely.get(shown[0].id) ?? 0) >= CLEARLY)) ? 0 : -1;
  const at = moved == null ? top : Math.min(moved, rows - 1);
  useEffect(() => {
    if (moved != null) ref.current?.querySelector('.who-row.at')?.scrollIntoView?.({ block: 'nearest' });
  }, [moved]);
  const cur = props.current ?? null;
  const ids = props.group?.faceIds ?? [props.face.id];
  const what = props.group?.what ?? 'a face';
  /** Takes the name off this face ("not this person": it won't be suggested for them again). */
  const unname = async () => {
    if (cur) await api.facesReject(ids, cur.id);
  };

  const accept = async (f: FolderCard) => {
    setBusy(true);
    try {
      const not = props.group?.not ?? [];
      const r = await sayAboutFaces([...ids, ...not], `Named ${what} ${f.name}`, async () => {
        const a = await api.facesAccept(ids, f.id, props.group && (props.group.seen ?? []));
        if (not.length) await api.facesReject(not, f.id);
        return a;
      });
      props.onDone(props.group ? `Named ${what} as ${f.name}.${unsureNote(r?.unsure)}` : cur ? `Changed to ${f.name}` : `Marked as ${f.name}`);
    } catch (e) {
      setBusy(false);
      props.onDone(`Couldn't save that: ${errText(e)}`, true);
    }
  };

  /** A new person with this name, where most people's folders are. */
  const makeNew = async (name: string) => {
    const all = await personFolders();
    const parent = homeOfPeople(all);
    // Somebody with that name, wherever their folder is: probably them.
    const known = all.find((f) => foldName(f.name) === foldName(name));
    if (known) return setTaken(known);
    try {
      const r = await newPerson(name, ids, props.group, parent);
      personFolders(true).catch(() => {});
      props.onDone(props.group ? `Made “${name}” · named ${what}.${unsureNote(r?.unsure)}` : `Made a folder for ${name}`);
    } catch (e) {
      // The name of a folder that is there: it can be theirs.
      const there = folderCalled(await api.folders().catch(() => []), name, parent);
      if (!there) throw e;
      setTaken(there);
    }
  };
  const take = async (row: number) => {
    if (busy || row < 0) return;
    if (row < shown.length) return accept(shown[row]);
    if (!fresh) return;
    setBusy(true);
    try {
      await makeNew(typed);
      setBusy(false);
    } catch (e) {
      setBusy(false);
      props.onDone(`Couldn't make “${typed}”: ${errText(e)}`, true);
    }
  };

  // Shown above everything (the picture may be inside a moving, scaled layer).
  return createPortal(
    <div onPointerDown={(e) => e.stopPropagation()} onMouseDown={(e) => e.stopPropagation()} onKeyDown={(e) => e.stopPropagation()}
      onContextMenu={(e) => e.stopPropagation()} onWheel={(e) => e.stopPropagation()}>
      <div ref={ref} className="who-pop" role="dialog" aria-label={cur ? `Change ${cur.name}` : 'Who is this?'}
        style={{ left: Math.min(props.left, window.innerWidth - 260), top: Math.min(props.top, window.innerHeight - 320) }}
        onKeyDown={(e) => {
          if (e.key === 'Escape') props.onClose();
          if (e.nativeEvent.isComposing) return;
          if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
            e.preventDefault();
            if (rows) setMoved(e.key === 'ArrowDown' ? Math.min(rows - 1, at + 1) : Math.max(0, at - 1));
          }
          // (On a button Enter presses that button. A key held down names nobody else.)
          if (e.key === 'Enter' && !e.repeat && (e.target as HTMLElement).tagName === 'INPUT') {
            e.preventDefault();
            void take(at);
          }
        }}>
        {cur ? (
          <>
            <span className="row" style={{ justifyContent: 'space-between', gap: 8 }}>
              <span>This is <b>{cur.name}</b></span>
              {props.onShowPerson && <button type="button" className="link" onClick={() => props.onShowPerson!(cur.id)}>See all</button>}
            </span>
            <button type="button" className="btn btn-sm" disabled={busy}
              onClick={async () => {
                setBusy(true);
                try {
                  await sayAboutFaces(ids, `Not ${cur.name}`, unname);
                  props.onDone(`Not ${cur.name} any more`);
                } catch (e) {
                  setBusy(false);
                  props.onDone(`Couldn't change it: ${errText(e)}`, true);
                }
              }}>This isn't {cur.name}</button>
            <span className="faint" style={{ fontSize: 12 }}>Or change it to:</span>
          </>
        ) : <b>Who is this?</b>}
        <input autoComplete="off" className="input small" autoFocus placeholder="Search people…" value={q} onChange={(e) => setQ(e.target.value)} aria-label="Search people" />
        <div className="who-list">
          {list === null && <span className="faint">Loading…</span>}
          {list !== null && rows === 0 && <span className="faint">{list.length ? 'Nobody with that name.' : 'No person folders yet.'}</span>}
          {shown.map((f, k) => (
            <button key={f.id} type="button" className={`who-row${likely.has(f.id) ? ' likely' : ''}${k === at ? ' at' : ''}`} disabled={busy} onClick={() => accept(f)}
              title={likely.has(f.id) ? `Looks ${likely.get(f.id)}% like ${f.name}` : undefined}>
              This is <b>{f.name}</b>
              {likely.has(f.id) && <span className="who-likely">{likely.get(f.id)}%</span>}
            </button>
          ))}
          {fresh && (
            <button type="button" className={`who-row${at === shown.length ? ' at' : ''}`} disabled={busy} title="A person folder is made for them. Nothing is moved."
              onClick={() => void take(shown.length)}>New person <b>“{typed}”</b></button>
          )}
        </div>
        <div className="row" style={{ gap: 6 }}>
          <button type="button" className="btn btn-sm" style={{ flex: 1 }} disabled={busy} onClick={() => setNaming(true)}>New person…</button>
          <button type="button" className="btn btn-sm" style={{ flex: 1 }} disabled={busy} title="Hide this face: it's never suggested or asked about again (People → Hidden people shows it again)"
            onClick={async () => {
              setBusy(true);
              try {
                await sayAboutFaces(ids, `Hid ${what} (not important)`, async () => {
                  await unname();
                  await api.facesHide(ids, true);
                });
                props.onDone('Hidden: not important');
              } catch (e) {
                setBusy(false);
                props.onDone(`Couldn't hide it: ${errText(e)}`, true);
              }
            }}>Not important</button>
        </div>
      </div>
      {naming && (
        <PromptDialog title="New person" label="Name" confirm="Create" initial={q.trim()}
          hint="A person folder is made for them, and every photo they are recognised in shows on their page. Nothing is moved."
          onClose={() => setNaming(false)}
          onSubmit={(name) => makeNew(name.trim())} />
      )}
      {taken && (
        <ConfirmDialog title={taken.person ? `There is already a person called “${taken.name}”` : `There is already a folder called “${taken.name}”`}
          confirm={taken.person ? `This is ${taken.name}` : `Use the folder “${taken.name}” as this person`} cancel="Another name"
          onCancel={() => { setTaken(null); setNaming(true); }} onClose={() => setTaken(null)}
          onConfirm={async () => {
            const r = await folderAsPerson(taken, ids, props.group);
            personFolders(true).catch(() => {});
            props.onDone(props.group ? `Named ${what} as ${taken.name}.${unsureNote(r?.unsure)}` : `Marked as ${taken.name}`);
          }}>
          {taken.person ? 'Is it the same person?' : "It becomes this person's folder. Nothing in it is moved or changed."}
        </ConfirmDialog>
      )}
    </div>,
    document.body,
  );
}
