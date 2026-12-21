// The folder cards (All folders, and a folder's subfolders). Memoised like the
// sidebar's rows (folderacts.ts): a card draws again only when its own folder,
// its place at the edge or whether it is selected changes.

import { memo, useRef } from 'react';
import type { FolderCard } from '../../api';
import { leaveCard, setHoveredCard } from '../../components/CoverImg';
import { Dropdown } from '../../components/Dialogs';
import { FolderMark } from '../../components/FolderLook';
import { LeftOutIcon, PinIcon } from '../../components/Icons';
import { useMember, type MemberStore } from '../../selection';
import { count } from '../../text';
import { middleButton, type FolderActs } from './folderacts';
import { FolderCover } from './FolderCover';

type Preview = 'all' | 'hover' | 'off';

const inMenu = (e: React.MouseEvent) => !!(e.target as HTMLElement).closest('.dropdown');

const Card = memo(function Card({ f, path, edge, preview, whole, selected, acts }: {
  f: FolderCard;
  /** Say where it is ("Trips › 2019 ·"). */
  path: boolean;
  /** In the first / last column (the fanned-out pictures stay inside the page). */
  edge: string;
  preview: Preview;
  whole: boolean;
  selected: MemberStore;
  acts: FolderActs;
}) {
  const sel = useMember(selected, f.id);
  const cover = useRef<HTMLButtonElement>(null);
  return (
    <div className={`fcard${sel ? ' fsel' : ''}`} data-card={f.id} data-drop={`folder:${f.id}`} onContextMenu={(e) => acts.context(e, f)}
      onClick={(e) => { if (!inMenu(e)) acts.click(e, f, 'cards'); }}
      onDoubleClick={(e) => { if (!inMenu(e)) acts.open(f); }}
      style={f.color ? { ['--fcolor' as string]: f.color } : undefined}
      onPointerEnter={() => setHoveredCard(f.id)} onPointerLeave={() => leaveCard(f.id)}>
      <button ref={cover} type="button" className={`fcover${f.coverKind === 'pdf' || f.coverKind === 'text' ? ' doc' : ''}${f.color ? ' tinted' : ''}`}
        onPointerDown={(e) => acts.drag(e, f)} {...middleButton(f, acts)} aria-label={f.name}
        title="Click to select · double-click (or Enter) to open · Ctrl/Shift + click to select several · middle-click: new tab · Shift + middle-click to play · drag onto a folder to move">
        <FolderCover f={f} preview={preview} whole={whole} edge={edge} box={cover} />
        {f.pinned && <span className="pin-badge" title="Pinned"><PinIcon size={12} /></span>}
        <span className="drop-label">Drop here</span>
      </button>
      <div className="fmeta">
        <div style={{ flex: 1, minWidth: 0 }}>
          <div className="fname ellipsis"><FolderMark f={f} />{f.name}
            {f.leftOut != null && <span className="left-out" title="Stays out of the river, Today’s pick, Memories, Random journey and the slot machine"><LeftOutIcon size={12} /></span>}
          </div>
          <div className="faint ellipsis" style={{ fontSize: 12 }}>
            {path && f.path.length > 0 ? `${f.path.map((c) => c.name).join(' › ')} · ` : ''}
            {count(f.items)} items{f.subfolders ? ` · ${f.subfolders} subfolder${f.subfolders > 1 ? 's' : ''}` : ''}
          </div>
        </div>
        <Dropdown className="btn btn-icon btn-sm ghost" ariaLabel={`${f.name} options`} label="⋯" items={() => acts.menu(f)} />
      </div>
    </div>
  );
});

export const FolderCards = memo(function FolderCards(p: {
  folders: FolderCard[];
  /** How many in a row. */
  per: number;
  path: boolean;
  preview: Preview;
  whole: boolean;
  selected: MemberStore;
  acts: FolderActs;
}) {
  return (
    <div className="fgrid" style={{ gridTemplateColumns: `repeat(${p.per}, minmax(0, 1fr))` }}>
      {p.folders.map((f, i) => (
        <Card key={f.id} f={f} path={p.path} edge={`${i % p.per === 0 ? ' edge-l' : ''}${i % p.per === p.per - 1 ? ' edge-r' : ''}`}
          preview={p.preview} whole={p.whole} selected={p.selected} acts={p.acts} />
      ))}
    </div>
  );
});
