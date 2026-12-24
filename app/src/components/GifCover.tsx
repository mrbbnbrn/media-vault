// A folder cover that is a GIF, playing: its small preview clip where it has one
// (a video the graphics card decodes), else the GIF itself. It lies over the
// cover's still. While previews rest (the viewer on top, the window hidden) the
// clip pauses as every player does; a GIF can't, so it makes way for the still.

import { useEffect, useState, type CSSProperties } from 'react';
import { api, mediaUrl } from '../api';
import { onPreviewMade, wantCoverClip } from '../previews';
import { usePreviewsPaused } from '../playslots';
import { onVaultClosed } from '../vaultclosed';
import { CoverVideo } from './VideoPreview';

/** Which GIFs have a clip (a folder card only knows its cover's number and kind). */
const clips = new Map<number, boolean>();
onVaultClosed(() => clips.clear());
onPreviewMade((id, kind) => {
  if (kind === 'tiny') clips.set(id, true);
});

/** Has it a preview clip? (Asked once; undefined until known.) */
function useClip(id: number): boolean | undefined {
  const [, again] = useState(0);
  useEffect(() => {
    if (clips.has(id)) return;
    let live = true;
    const know = (has: boolean) => {
      if (!live) return;
      if (!clips.has(id)) clips.set(id, has);
      again((n) => n + 1);
    };
    api.itemsByIds([id]).then((l) => know(!!l[0]?.tiny), () => know(false));
    return () => {
      live = false;
    };
  }, [id]);
  return clips.get(id);
}

export function GifCover({ id, className = 'gif-cover', style }: { id: number; className?: string; style?: CSSProperties }) {
  const clip = useClip(id);
  const resting = usePreviewsPaused();
  useEffect(() => (clip === false ? wantCoverClip(id) : undefined), [clip, id]);
  if (clip === undefined) return null;
  if (clip) return style ? <span className="pround-vid" style={style}><CoverVideo id={id} light /></span> : <CoverVideo id={id} light />;
  return resting ? null : <img className={className} src={mediaUrl(id)} alt="" draggable={false} style={style} />;
}
