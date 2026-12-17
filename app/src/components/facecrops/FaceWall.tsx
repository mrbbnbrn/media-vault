// The face wall: every face of a person, cut out of their photos, oldest to
// newest, under a heading per month. Clicking a face opens its photo, like
// clicking a tile. Shown instead of the grid on a person's page and on a
// search for one person.

import { errText } from '../../text';
import { useEffect, useMemo, useState } from 'react';
import { api, type PersonFace } from '../../api';
import { bigEnough, byMonth } from '../../facecrops';
import { onFacesPutBack, sayAboutFaces, sayWithUndo } from '../../facesaid';
import { say } from '../../messages';
import { saveViewerPrefs, useViewerPrefs } from '../../prefs';
import { plural } from '../../undo';
import { FaceTile } from './FaceTile';
import { MinFaceSlider, PicturesOnly } from './MinFace';
import './facecrops.css';

export function FaceWall(props: { person: number; name: string; onOpen: (mediaId: number) => void; onContext?: (e: React.MouseEvent, mediaId: number) => void; tick?: number }) {
  const prefs = useViewerPrefs();
  const [all, setAll] = useState<PersonFace[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [min, setMin] = useState(prefs.faceWallMin ?? 40);
  useEffect(() => {
    let alive = true;
    setAll(null);
    setError(null);
    api.faceCropsList(props.person).then((l) => alive && setAll(l)).catch((e) => alive && setError(errText(e)));
    return () => {
      alive = false;
    };
  }, [props.person, props.tick]);
  // "Wrong faces…": click the ones that aren't them, then say so for all of them at once.
  const [wrong, setWrong] = useState<Set<number> | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => setWrong(null), [props.person]);
  // Ctrl+Z put them back.
  useEffect(() => onFacesPutBack(() => {
    api.faceCropsList(props.person).then(setAll).catch(() => {});
  }), [props.person]);
  const pick = (id: number) => setWrong((w) => {
    const n = new Set(w);
    if (n.has(id)) n.delete(id);
    else n.add(id);
    return n;
  });
  const notThem = async () => {
    const ids = [...(wrong ?? [])];
    if (!ids.length) return;
    setBusy(true);
    try {
      const text = `${plural(ids.length, 'face')} marked as not ${props.name}`;
      await sayAboutFaces(ids, text, () => api.facesReject(ids, props.person));
      const gone = new Set(ids);
      setAll((l) => l && l.filter((f) => !gone.has(f.id)));
      setWrong(null);
      sayWithUndo(`${text}. Say who they are on the People page.`);
    } catch (e) {
      say(`Couldn't change it: ${errText(e)}`, 'problem');
    } finally {
      setBusy(false);
    }
  };
  const groups = useMemo(() => byMonth(bigEnough(all ?? [], min)), [all, min]);
  const date = (s: number) => new Date(s * 1000).toLocaleDateString('en-GB', { day: 'numeric', month: 'short', year: 'numeric' });

  return (
    <div className="fc-wall">
      <div className="fc-wall-bar">
        <MinFaceSlider faces={all ?? []} value={min} onChange={setMin} onCommit={(v) => { saveViewerPrefs({ faceWallMin: v }).catch(() => {}); }} />
        <PicturesOnly />
        {!!all?.length && (wrong ? (
          <span className="row" style={{ gap: 8, marginLeft: 'auto' }}>
            <span className="faint">Click every face that isn't {props.name}.</span>
            <button type="button" className="btn btn-sm btn-primary" disabled={busy || !wrong.size} onClick={notThem}>
              {wrong.size === 1 ? `This isn't ${props.name}` : `${wrong.size.toLocaleString()} aren't ${props.name}`}
            </button>
            <button type="button" className="btn btn-sm" disabled={busy} onClick={() => setWrong(null)}>Cancel</button>
          </span>
        ) : (
          <button type="button" className="btn btn-sm" style={{ marginLeft: 'auto' }} title={`Tick faces that were named ${props.name} by mistake and take the name off all of them`}
            onClick={() => setWrong(new Set())}>Wrong faces…</button>
        ))}
      </div>
      {error ? <p className="faint">{error}</p>
        : all == null ? <p className="faint">Finding faces…</p>
        : !all.length ? <p className="faint">No named faces of {props.name} in pictures yet. Faces you name on the People page show up here.</p>
        : !groups.length ? <p className="faint">No faces are this big. Lower “Smallest face”.</p>
        : groups.map((g) => (
          <section key={`${g.label}-${g.faces[0].id}`} className="fc-month">
            <h3>{g.label} <span className="faint">· {g.faces.length}</span></h3>
            <div className="fc-month-faces">
              {g.faces.map((f) => (
                <FaceTile key={f.id} face={f} size={96} round picked={wrong?.has(f.id)}
                  title={wrong ? `Click if this isn't ${props.name}` : `${date(f.date)} · ${Math.round(f.facePx)} px face — click to open the photo`}
                  onOpen={() => (wrong ? pick(f.id) : props.onOpen(f.mediaId))} onContext={props.onContext ? (e) => props.onContext!(e, f.mediaId) : undefined} />
              ))}
            </div>
          </section>
        ))}
    </div>
  );
}
