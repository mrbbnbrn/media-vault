// Under a 3D model in the model choosers (depth, subject outlines, background
// fill): how long it takes on this PC, and "Doesn't fit in the graphics card's
// memory" with the model that suits it better. Sizes and times are measured
// while the models run here (gpuroom.rs, kept between starts); a model that
// doesn't fit still works, only slower.

import { useEffect, useState } from 'react';
import { api, type ModelFit } from '../api';
import { suggestInstead, timeText, type Choosable } from '../modelfit';

let cache: ModelFit[] | null = null;

export function useModelFit(): ModelFit[] {
  const [fit, setFit] = useState<ModelFit[]>(cache ?? []);
  useEffect(() => {
    let alive = true;
    api.modelsFit().then((f) => {
      cache = f;
      if (alive) setFit(f);
    }).catch(() => {});
    return () => {
      alive = false;
    };
  }, []);
  return fit;
}

const gb = (mb: number) => (mb / 1024).toFixed(1);

/** The warning for one model, when it's the one in use and it doesn't fit, and what to use instead (`onPick` chooses it). */
export function FitWarning({ fit, model, show, models, onPick }: { fit: ModelFit[]; model: string; show: boolean; models?: Choosable[]; onPick?: (id: string) => void }) {
  const f = fit.find((x) => x.model === model);
  if (!show || !f || f.fits) return null;
  const s = models ? suggestInstead(models, fit, model) : null;
  return (
    <span className="depth-model-problem">
      This doesn't fit in the graphics card's memory (it needs about {gb(f.needMb)} GB, the card has {gb(f.cardMb)} GB for the app), so it will be slower than expected.
      {s && <>
        {' '}{s.twin ? `${s.name} gives the same result in about half the memory` : `${s.name} fits`}
        {s.installed && onPick
          ? <>: <button type="button" className="link" onClick={(e) => { e.preventDefault(); onPick(s.id); }}>use {s.name}</button>.</>
          : s.installed ? '.' : `: get ${s.zip} from the Releases page and pick it in Settings → About → Install an update (or unzip it next to the app).`}
      </>}
    </span>
  );
}

/** "Takes 0.4 s per picture here (graphics card)", once the model has run on this PC. */
export function FitTime({ fit, model }: { fit: ModelFit[]; model: string }) {
  const t = timeText(fit.find((x) => x.model === model));
  return t ? <span className="faint">{t}</span> : null;
}
