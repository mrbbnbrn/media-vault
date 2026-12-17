// The folders in the sidebar: the tree, the pinned list, and the compact strip.
// Each row is memoised (folderacts.ts says why) and asks the selection store
// itself whether it is selected, so a click draws two rows again, not all of them.

import { memo } from 'react';
import type { FolderCard } from '../../api';
import { CoverImg } from '../../components/CoverImg';
import { FolderMark } from '../../components/FolderLook';
import { Framed } from '../../components/FramedCover';
import { ChevronIcon, FaceIcon, FolderIcon, PinIcon } from '../../components/Icons';
import { RoundCover } from '../../components/RoundCover';
import { useMember, type MemberStore } from '../../selection';
import { count } from '../../text';
import { middleButton, type FolderActs } from './folderacts';

/** A folder's little picture (its cover), or the folder icon. */
export function FolderPic({ f, size }: { f: FolderCard; size: number }) {
  if (f.cover && f.person) return <RoundCover folder={f} size={size} className="side-round" />;
  if (f.cover && f.coverPos) {
    return <Framed pos={f.coverPos} className="side-cover" style={{ width: size, height: size }}><CoverImg id={f.cover} small={size <= 80} /></Framed>;
  }
  if (f.cover) return <CoverImg id={f.cover} small={size <= 80} className="side-cover" style={{ width: size, height: size }} />;
  return f.emoji ? null : <FolderIcon size={Math.round(size * 0.9)} />;
}

interface ListProps {
  folders: FolderCard[];
  /** The folder that is open (null: none of them). */
  openId: number | null;
  selected: MemberStore;
  acts: FolderActs;
}
interface RowProps { f: FolderCard; open: boolean; selected: MemberStore; acts: FolderActs }

const pathOf = (f: FolderCard) => f.path.map((c) => c.name).concat(f.name).join(' › ');

function RowName({ f }: { f: FolderCard }) {
  return (
    <>
      <FolderPic f={f} size={18} /><FolderMark f={f} /> <span className="ellipsis">{f.name}</span>
      {f.person && <span className="person-mark" title="Person folder (face recognition)"><FaceIcon size={11} /></span>}
    </>
  );
}

const TreeRow = memo(function TreeRow({ f, open, cut, folded, selected, acts }: RowProps & { cut: boolean; folded: boolean }) {
  const sel = useMember(selected, f.id);
  return (
    <div className={`side-row tree${open ? ' on' : ''}${sel ? ' fsel' : ''}${cut ? ' cut' : ''}`} data-drop={`folder:${f.id}`} data-order={f.id}
      style={{ paddingLeft: 6 + f.depth * 16 }} onContextMenu={(e) => acts.context(e, f)}>
      {f.subfolders > 0 ? (
        <button type="button" className="twisty" aria-label={folded ? 'Expand' : 'Collapse'} onClick={() => acts.fold(f.id)}><ChevronIcon open={!folded} /></button>
      ) : <span className="twisty" />}
      <button type="button" className="tree-name" onClick={(e) => acts.click(e, f, 'tree')} onPointerDown={(e) => acts.drag(e, f)} {...middleButton(f, acts)}
        title="Click to open · Ctrl/Shift + click to select several · middle-click: new tab · Shift + middle-click to play · drag onto a folder to move it, onto its top or bottom edge to put it before or after">
        <RowName f={f} />
      </button>
      <span className="count">{count(f.items)}</span>
    </div>
  );
});

export const TreeFolders = memo(function TreeFolders(p: ListProps & { cut: ReadonlySet<number> | undefined; folded: ReadonlySet<number> }) {
  return p.folders.map((f) => (
    <TreeRow key={f.id} f={f} open={p.openId === f.id} cut={!!p.cut?.has(f.id)} folded={p.folded.has(f.id)} selected={p.selected} acts={p.acts} />
  ));
});

const PinnedRow = memo(function PinnedRow({ f, open, selected, acts }: RowProps) {
  const sel = useMember(selected, f.id);
  return (
    <div className={`side-row tree${open ? ' on' : ''}${sel ? ' fsel' : ''}`} data-drop={`folder:${f.id}`} data-order={`pin:${f.id}`} onContextMenu={(e) => acts.context(e, f)}>
      <span className="twisty" />
      <button type="button" className="tree-name" onClick={(e) => acts.click(e, f, 'pinned')} onPointerDown={(e) => acts.drag(e, f)} {...middleButton(f, acts)}
        title={`${pathOf(f)} — drag onto another folder to move it, onto a pinned folder's top or bottom edge to arrange the pinned list`}>
        <RowName f={f} />
      </button>
      <span className="count">{count(f.items)}</span>
    </div>
  );
});

export const PinnedFolders = memo(function PinnedFolders(p: ListProps) {
  return p.folders.map((f) => <PinnedRow key={f.id} f={f} open={p.openId === f.id} selected={p.selected} acts={p.acts} />);
});

const RailRow = memo(function RailRow({ f, open, selected, acts }: RowProps) {
  const sel = useMember(selected, f.id);
  const parent = f.subfolders > 0;
  return (
    <button type="button" data-drop={`folder:${f.id}`} data-order={f.id}
      className={`rail-folder${parent ? ' parent' : ''}${f.depth > 0 ? ' sub' : ''}${open ? ' on' : ''}${sel ? ' fsel' : ''}`}
      title={pathOf(f)} aria-label={f.name}
      onClick={(e) => acts.click(e, f, 'tree')} onPointerDown={(e) => acts.drag(e, f)} onContextMenu={(e) => acts.context(e, f)} {...middleButton(f, acts)}>
      {parent && <span className="rail-shape" aria-hidden="true" />}
      {f.cover && f.person ? <RoundCover folder={f} className="rail-round" />
        // (a framed cover borrows the blank tile's size and selection ring)
        : f.cover && f.coverPos ? <Framed pos={f.coverPos} className="rail-blank"><CoverImg id={f.cover} small /></Framed>
        : f.cover ? <CoverImg id={f.cover} small /> : <span className="rail-blank">{f.emoji ?? <FolderIcon size={14} />}</span>}
      {f.pinned && <span className="rail-pin" aria-hidden="true"><PinIcon size={9} /></span>}
    </button>
  );
});

/** The compact sidebar: pictures only. */
export const RailFolders = memo(function RailFolders(p: ListProps) {
  return p.folders.map((f) => <RailRow key={f.id} f={f} open={p.openId === f.id} selected={p.selected} acts={p.acts} />);
});
