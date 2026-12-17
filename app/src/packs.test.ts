import { describe, expect, it } from 'vitest';
import { NO_DEPTH_PACK } from './depth';
import { engineProblem, NO_FACE_PACK } from './ml/facescan';
import { packText } from './packs';

/** As the app says it (NO_RUNTIME in upscale.rs). */
const NO_RUNTIME = 'One small download is missing, the part all AI models share: get MediaVault-runtime-windows.zip from the Releases page and unzip it next to the app.';

describe('what is missing when an AI download can’t be used', () => {
  it('names the shared part alone: the model itself is there', () => {
    expect(packText(NO_RUNTIME, NO_DEPTH_PACK)).toBe(NO_RUNTIME);
    expect(engineProblem({ available: false, problem: NO_RUNTIME })).toBe(NO_RUNTIME);
    expect(engineProblem({ available: false, problem: NO_RUNTIME })).not.toContain('MediaVault-faces');
  });
  it('says where to get a model that isn’t there or isn’t whole, and nothing beside another reason', () => {
    expect(packText(null, NO_FACE_PACK)).toBe(NO_FACE_PACK);
    expect(packText("The depth pack isn't installed.", NO_DEPTH_PACK)).toBe(NO_DEPTH_PACK);
    expect(packText('The depth pack is incomplete (model.onnx is missing).', NO_DEPTH_PACK)).toBe(`The depth pack is incomplete (model.onnx is missing). ${NO_DEPTH_PACK}`);
    expect(packText("The upscaler couldn't start (no memory).", NO_DEPTH_PACK)).toBe("The upscaler couldn't start (no memory).");
  });
});
