// "This model is too big for your graphics card, and its half-size twin does the
// same": said in the viewer, where you wait for it, not only in the 3D settings.
// Once after the app starts, and never again once it was closed by hand. With the
// twin installed there is nothing to say: it stands in for the full one by itself
// (depth.rs / subject.rs `choose`).

import { getSwitch, setSwitch } from './switches';
import { api } from './api';
import { say } from './messages';
import { suggestInstead } from './modelfit';

const CLOSED = 'mv-half-size-seen';
const closed = (): string[] => {
  try {
    return (getSwitch(CLOSED) ?? '').split(' ').filter(Boolean);
  } catch {
    return [];
  }
};
const told = new Set<string>();

/** This model just worked for the picture on screen. */
export async function hintHalfSize(kind: 'depth' | 'outline', model: string): Promise<void> {
  if (told.has(model) || closed().includes(model)) return;
  try {
    const fit = await api.modelsFit();
    if (fit.find((f) => f.model === model)?.fits !== false) return;
    const models = kind === 'depth' ? await api.depthModels() : await api.subjectModels();
    const s = suggestInstead(models, fit, model);
    if (!s?.twin || s.installed || !s.zip || told.has(model)) return;
    told.add(model);
    const never = () => {
      try {
        setSwitch(CLOSED, [...new Set([...closed(), model])].join(' '));
      } catch { /* said again after the next start */ }
    };
    const name = models.find((m) => m.id === model)?.name ?? model;
    say(
      `3D is slow here because the ${kind} model “${name}” is too big for this graphics card. Its half-size version gives the same result: get ${s.zip} from the Releases page and pick it in Settings → About → Install an update…. It is then used by itself.`,
      'note', { label: "Don't show again", run: never }, never,
    );
  } catch { /* nothing to say then */ }
}
