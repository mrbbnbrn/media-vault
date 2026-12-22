"""Exports MoGe-2 ViT-L (Microsoft; code MIT, weights CC BY-NC-SA 4.0: not for
commercial use) to ONNX for the app's optional depth packs, and checks the
result against PyTorch.

Used by .github/workflows/mogemodel.yml, with the MoGe source checked out in MoGe/.

  python moge_export.py <out dir>

Writes <out dir>/model.onnx (fp32) and <out dir>/export.json.

The model takes one 1 x 3 x SIDE x SIDE picture (RGB 0-1; it normalises it itself) and gives one 1 x SIDE x
SIDE "depth" (bigger = farther), like Depth Anything 3's pack. MoGe gives a point
map whose distance is only known up to a shift; its own code finds that shift
afterwards with scipy, which can't be exported. Here the same least squares (the
points must project back to where they are in the picture) is solved over a
fine row of candidate shifts, twice, with plain operators. The app squeezes a
picture into a square, so the two focal lengths are found separately.
What MoGe masks out (the sky) is put at the farthest distance.
"""

import hashlib
import json
import os
import sys
import time
from pathlib import Path

os.environ["XFORMERS_DISABLED"] = "1"

import numpy as np
import torch
import torch.nn as nn

sys.path.insert(0, "MoGe")
OUT = Path(sys.argv[1])
OUT.mkdir(parents=True, exist_ok=True)
REPO, REV = "microsoft/moge-2-vitl-normal", "645fabb53d03bef4aba84af20855c47b5dc0fe50"
SIDE = int(os.environ.get("MOGE_SIDE", "560"))
TOKENS = (SIDE // 14) ** 2
GRID = 40  # points each way the shift is worked out from
MIN_CORR = 0.995


def errors(near, xy, z, uv, w):
    """How badly the points project back, for each candidate: `near` = how far the nearest point would be (n)."""
    zs = z[None] - z_min(z, w) + near[:, None]                       # n x p
    q = xy[None] / zs[..., None]                                      # n x p x 2
    f = (w[None, :, None] * uv[None] * q).sum(1) / (w[None, :, None] * q * q).sum(1).clamp(min=1e-9)
    d = f[:, None] * q - uv[None]
    return (w[None, :, None] * d * d).sum(2).mean(1)


def z_min(z, w):
    return torch.where(w > 0, z, torch.full_like(z, 1e6)).amin()


class Depth(nn.Module):
    def __init__(self, net):
        super().__init__()
        self.net = net
        s = torch.linspace(-1 + 1 / GRID, 1 - 1 / GRID, GRID)
        v, u = torch.meshgrid(s, s, indexing="ij")
        self.register_buffer("uv", torch.stack([u, v], -1).reshape(-1, 2))
        # The nearest point at 1/100 to 100 times the scene's own depth; then finely around the best one.
        self.register_buffer("coarse", torch.logspace(-2, 2, 81))
        self.register_buffer("fine", torch.logspace(-0.05, 0.05, 41))
        step = SIDE // GRID
        self.register_buffer("pick", torch.arange(GRID) * step + step // 2)

    def forward(self, image):
        o = self.net(image, TOKENS)
        pts, mask = o["points"][0], o["mask"][0]
        few = pts.index_select(0, self.pick).index_select(1, self.pick).reshape(-1, 3)
        w = (mask.index_select(0, self.pick).index_select(1, self.pick).reshape(-1) > 0.5).float()
        w = torch.where(w.sum() > 25, w, torch.ones_like(w))
        xy, z = few[:, :2], few[:, 2]
        lo = z_min(z, w)
        scale = ((w * (z - lo)).sum() / w.sum()).clamp(min=1e-4)
        near = self.coarse * scale
        best = near.index_select(0, errors(near, xy, z, self.uv, w).argmin().reshape(1))
        near = self.fine * best
        best = near.index_select(0, errors(near, xy, z, self.uv, w).argmin().reshape(1))
        depth = (pts[..., 2] - lo + best).clamp(min=1e-4)
        ground = mask > 0.5
        far = torch.where(ground, depth, torch.zeros_like(depth)).amax()
        far = torch.where(far > 0, far, depth.amax())
        return torch.where(ground, depth, far.expand_as(depth))[None]


def pictures():
    from PIL import Image
    from skimage import data

    out = []
    for n in ("astronaut", "chelsea", "coffee", "rocket"):
        a = Image.fromarray(getattr(data, n)()).convert("RGB").resize((SIDE, SIDE), Image.BICUBIC)
        out.append((n, (np.asarray(a, np.float32) / 255).transpose(2, 0, 1)[None]))
    return out


def corr(a, b):
    a, b = np.log(np.maximum(a, 1e-6)).ravel().astype(np.float64), np.log(np.maximum(b, 1e-6)).ravel().astype(np.float64)
    return float(np.corrcoef(a, b)[0, 1]) if np.isfinite(b).all() else -1.0


def main():
    from huggingface_hub import hf_hub_download
    from moge.model.v2 import MoGeModel

    (OUT / "weights-README.md").write_bytes(Path(hf_hub_download(REPO, "README.md", revision=REV)).read_bytes())
    net = MoGeModel.from_pretrained(hf_hub_download(REPO, "model.pt", revision=REV)).eval().float()
    pics = pictures()
    # The authors' own way, for comparison (their shift, on the same square picture).
    theirs = {}
    for n, x in pics:
        o = net.infer(torch.from_numpy(x[0]), num_tokens=TOKENS, use_fp16=False, apply_mask=False)
        theirs[n] = (o["depth"].numpy(), o["mask"].numpy())
    if hasattr(net, "normal_head"):
        del net.normal_head
    net.onnx_compatible_mode = True
    wrap = Depth(net).eval()
    refs = {}
    rows = []
    with torch.no_grad():
        for n, x in pics:
            refs[n] = wrap(torch.from_numpy(x)).numpy()[0]
            d, m = theirs[n]
            m = m > 0.5
            rows.append({"picture": n, "correlationWithAuthorsDepth": corr(d[m], refs[n][m]), "ground": float(m.mean())})
            print(rows[-1], flush=True)
        path = OUT / "model.onnx"
        torch.onnx.export(wrap, (torch.from_numpy(pics[0][1]),), str(path), dynamo=False, input_names=["image"], output_names=["depth"],
                          opset_version=17, do_constant_folding=True)
    del net, wrap
    import onnxruntime as ort

    s = ort.InferenceSession(str(path), providers=["CPUExecutionProvider"])
    for r, (n, x) in zip(rows, pics):
        t = time.time()
        got = s.run(None, {"image": x})[0][0]
        r["correlation"], r["cpuMs"] = corr(refs[n], got), (time.time() - t) * 1000
        print(f"  ONNX {n}: correlation {r['correlation']:.6f}, {r['cpuMs']:.0f} ms", flush=True)
    worst = min(r["correlation"] for r in rows)
    ours = min(r["correlationWithAuthorsDepth"] for r in rows)
    if worst < MIN_CORR or ours < 0.98:
        raise SystemExit(f"doesn't match: ONNX {worst:.4f} (need {MIN_CORR}), the authors' depth {ours:.4f} (need 0.98)")
    h = hashlib.sha256(path.read_bytes()).hexdigest()
    made = {"repo": REPO, "revision": REV, "side": SIDE, "tokens": TOKENS, "worstCorrelation": worst, "worstWithAuthorsDepth": ours,
            "pictures": rows, "sizeBytes": path.stat().st_size, "sha256": h}
    (OUT / "export.json").write_text(json.dumps(made, indent=2))
    print(json.dumps(made, indent=2))


if __name__ == "__main__":
    main()
