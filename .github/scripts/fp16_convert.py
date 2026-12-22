"""Turns one of the app's 3D models (fp32 ONNX, the exact file its pack ships)
into a half-precision (float16) copy for the "half precision" pack, and checks
it against the fp32 model.

Used by .github/workflows/depthhalf.yml (Depth Anything V2 Small),
depthmodels.yml (Depth Anything 3 Mono Large) and subjectmodels.yml (BiRefNet,
BiRefNet lite).

  python fp16_convert.py <fp32 model.onnx> <out model.onnx> [options] [pictures...]
    --side N        the square size the model takes (default 518)
    --mask          the output is a mask's logits (the last output): also checks
                    that the masks cover the same area (IoU >= 0.98)
    --keep32 A,B    operators that stay float32 besides the converter's own list
    --plain         the model takes RGB 0-1 as it is (it normalises it itself)
    --only PREFIX   only operators whose name starts like this are converted (the network;
                    what the wrapper works out around it stays float32)

The weights and the maths inside become float16; the input and output stay
float32 (keep_io_types), so the app feeds and reads it exactly like the full
model. The pack is marked graphics-card only ("gpuOnly": true in its
manifest): half precision is what makes it quicker and half as big on a
graphics card (DirectML), and on the processor it would be slower or stall, so
the app never runs it there.

Positions for GridSample (BiRefNet's deformable convolutions) are worked out in
float32: in float16 they would be a quarter of a pixel off at 1024 px.

The check runs both models on ONNX Runtime (the processor; the check is about
the numbers, not the speed) on several pictures: the outputs' correlation
must be >= 0.995 on every picture (and nothing may come out not-a-number), else
the job fails. Pictures: scikit-image's sample photos, any given, and a
synthetic scene. Writes <out>.json with what was made and how close it is.
"""

import argparse
import gc
import hashlib
import json
import time
from pathlib import Path

import numpy as np
import onnx
import onnx.inliner
import onnxruntime as ort
from onnxconverter_common import float16
from PIL import Image

_args = argparse.ArgumentParser()
_args.add_argument("src", type=Path)
_args.add_argument("dst", type=Path)
_args.add_argument("pictures", type=Path, nargs="*")
_args.add_argument("--side", type=int, default=518)
_args.add_argument("--mask", action="store_true")
_args.add_argument("--keep32", default="")
_args.add_argument("--plain", action="store_true")
_args.add_argument("--only", default="")
ARGS = _args.parse_args()
SRC, DST, EXTRA, SIDE = ARGS.src, ARGS.dst, ARGS.pictures, ARGS.side
MEAN = np.array([0.485, 0.456, 0.406], np.float32)
STD = np.array([0.229, 0.224, 0.225], np.float32)
MIN_CORR = 0.995
MIN_IOU = 0.98


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def pictures():
    out = []
    try:
        from skimage import data

        for name in ("astronaut", "chelsea", "coffee", "rocket", "camera"):
            try:
                out.append((name, Image.fromarray(getattr(data, name)()).convert("RGB")))
            except Exception as e:  # noqa: BLE001 — a missing sample is fine, the others still count
                print(f"(sample {name} not available: {e})")
    except ImportError:
        print("(scikit-image not installed: no sample photos)")
    for p in EXTRA:
        out.append((p.stem, Image.open(p).convert("RGB")))
    # A synthetic scene: a floor going away, a wall, a ball in front.
    yy, xx = np.mgrid[0:SIDE, 0:SIDE] / SIDE
    synth = np.stack([0.3 + 0.5 * yy, 0.35 + 0.3 * yy, 0.6 - 0.2 * yy], -1)
    synth[yy < 0.45] = [0.75, 0.72, 0.65]
    synth[(xx - 0.45) ** 2 + (yy - 0.65) ** 2 < 0.02] = [0.85, 0.2, 0.15]
    out.append(("synthetic", Image.fromarray((synth * 255).astype(np.uint8))))
    res = []
    for name, im in out:
        a = np.asarray(im.resize((SIDE, SIDE), Image.BICUBIC), np.float32) / 255.0
        res.append((name, (a if ARGS.plain else (a - MEAN) / STD).transpose(2, 0, 1)[None].astype(np.float32)))
    return res


def session(path):
    so = ort.SessionOptions()
    so.enable_cpu_mem_arena = False
    return ort.InferenceSession(str(path), so, providers=["CPUExecutionProvider"])


# What positions are worked out with, between the last weights and GridSample.
PLAIN = {"Add", "Sub", "Mul", "Div", "Concat", "Unsqueeze", "Squeeze", "Reshape", "Transpose", "Slice", "Gather", "Split", "Cast", "Expand", "Identity", "Neg", "Constant", "ConstantOfShape"}


def position_nodes(graph):
    """The names of the operators that work out where GridSample looks, and GridSample itself."""
    by_out = {o: n for n in graph.node for o in n.output if o}
    names, todo = set(), []
    for n in graph.node:
        if n.op_type == "GridSample":
            names.add(n.name)
            todo.append(n.input[1])
    while todo:
        n = by_out.get(todo.pop())
        if n is None or n.op_type not in PLAIN or n.name in names:
            continue
        names.add(n.name)
        todo.extend(i for i in n.input if i)
    # Their numbers too (the converter turns every stored weight into float16,
    # whoever reads it): as Constant operators of their own, left alone by name.
    stored = {t.name: t for t in graph.initializer if t.data_type == onnx.TensorProto.FLOAT}
    made = {}
    for n in graph.node:
        if n.name not in names:
            continue
        for k, i in enumerate(n.input):
            # (GridSample's picture is not a position.)
            if i not in stored or (n.op_type == "GridSample" and k == 0):
                continue
            if i not in made:
                made[i] = onnx.helper.make_node("Constant", [], [f"{i}_mv32"], name=f"Constant_mv32_{len(made)}", value=stored[i])
            n.input[k] = f"{i}_mv32"
    for c in made.values():
        names.add(c.name)
        graph.node.insert(0, c)
    return names


def skip_round_trips(model):
    """float32 -> float16 -> float32 between two operators that both stayed
    float32 loses digits for nothing: the second one reads the first's output."""
    F, F16 = onnx.TensorProto.FLOAT, onnx.TensorProto.FLOAT16
    to = lambda n: next((a.i for a in n.attribute if a.name == "to"), None)
    types = {v.name: v.type.tensor_type.elem_type for v in list(model.graph.value_info) + list(model.graph.input)}
    types.update({i.name: i.data_type for i in model.graph.initializer})
    down = {n.output[0]: n.input[0] for n in model.graph.node if n.op_type == "Cast" and to(n) == F16 and types.get(n.input[0]) == F}
    outputs = {o.name for o in model.graph.output}
    instead = {n.output[0]: down[n.input[0]] for n in model.graph.node if n.op_type == "Cast" and to(n) == F and n.input[0] in down and n.output[0] not in outputs}
    for n in model.graph.node:
        for k, i in enumerate(n.input):
            if i in instead:
                n.input[k] = instead[i]
    # The casts nobody reads any more go.
    while True:
        used = {i for n in model.graph.node for i in n.input} | outputs
        dead = [n for n in model.graph.node if n.op_type == "Cast" and not any(o in used for o in n.output)]
        if not dead:
            return len(instead)
        for n in dead:
            model.graph.node.remove(n)


def run_all(path, pics):
    """Every picture through the model; its memory is given back before the next model is loaded."""
    s = session(path)
    out = []
    for name, x in pics:
        t = time.time()
        y = s.run(None, {s.get_inputs()[0].name: x})[-1 if ARGS.mask else 0].astype(np.float64).ravel()
        out.append((y, (time.time() - t) * 1000))
        print(f"  {path.name} · {name}: {out[-1][1]:.0f} ms on the processor", flush=True)
    del s
    gc.collect()
    return out


def main():
    print(f"ONNX Runtime {ort.__version__}, onnx {onnx.__version__}")
    m = onnx.load(str(SRC))
    # One fixed size, the one the app sends: a model that takes any size computes its shapes as it
    # goes, and those helper values must not become float16.
    want = [1, 3, SIDE, SIDE]
    dims = m.graph.input[0].type.tensor_type.shape.dim
    if [d.dim_value for d in dims] != want:
        for d, n in zip(dims, want, strict=True):
            d.dim_value = n
        del m.graph.value_info[:]
        print(f"input fixed to {want}")
    # The export keeps each layer as a model-local function (torch's dynamo exporter): put them
    # inline first, so every operator is converted (the converter doesn't look inside functions).
    if len(m.functions):
        m = onnx.inliner.inline_local_functions(m)
        print(f"inlined: {len(m.graph.node)} operators, {len(m.functions)} functions left")
    # Sizes are fixed (518 x 518), so the arithmetic the exporter left for them (shapes, Resize
    # scales) folds into constants: ONNX Runtime's basic, standard-operator-only optimisations.
    # Otherwise the converter would turn those float32 helper values to float16 too.
    inlined = DST.with_name(DST.stem + "-fp32-inlined.onnx")
    folded = DST.with_name(DST.stem + "-fp32-folded.onnx")
    onnx.save(m, str(inlined))
    so = ort.SessionOptions()
    so.graph_optimization_level = ort.GraphOptimizationLevel.ORT_ENABLE_BASIC
    so.optimized_model_filepath = str(folded)
    ort.InferenceSession(str(inlined), so, providers=["CPUExecutionProvider"])
    m = onnx.load(str(folded))
    inlined.unlink()
    folded.unlink()
    print(f"folded: {len(m.graph.node)} operators")
    # Resize stays float32 (its scales must be float32; it is cheap): the converter puts casts around it.
    block = list(float16.DEFAULT_OP_BLOCK_LIST) + ["Resize"] + [o for o in ARGS.keep32.split(",") if o]
    # (Every operator needs a name of its own to be left alone by name.)
    seen = set()
    for k, n in enumerate(m.graph.node):
        if not n.name or n.name in seen:
            n.name = f"{n.op_type}_mv{k}"
        seen.add(n.name)
    positions = position_nodes(m.graph)
    print(f"{len(positions)} operators for positions stay float32")
    if ARGS.only:
        # (Not the very last operator: the converter only casts the output back after one it converted.)
        last = {o.name for o in m.graph.output}
        outside = {n.name for n in m.graph.node if not n.name.startswith(ARGS.only) and not last & set(n.output)}
        print(f"{len(outside)} operators outside {ARGS.only} stay float32")
        # Numbers they share with the network: copies of their own (as for the positions above).
        stored = {t.name: t for t in m.graph.initializer if t.data_type == onnx.TensorProto.FLOAT}
        made = {}
        for n in m.graph.node:
            if n.name not in outside:
                continue
            for k, i in enumerate(n.input):
                if i in stored:
                    if i not in made:
                        made[i] = onnx.helper.make_node("Constant", [], [f"{i}_out32"], name=f"Constant_out32_{len(made)}", value=stored[i])
                    n.input[k] = f"{i}_out32"
        for c in made.values():
            outside.add(c.name)
            m.graph.node.insert(0, c)
        positions |= outside
    half = float16.convert_float_to_float16(m, keep_io_types=True, op_block_list=block, node_block_list=sorted(positions))
    del m
    # The model's own casts to float32 (the exporter's) now feed float16 maths: they cast to
    # float16 instead (the converter turns their outputs' types, not their "to").
    types = {v.name: v.type.tensor_type.elem_type for v in half.graph.value_info}
    fixed = 0
    for n in half.graph.node:
        if n.op_type == "Cast" and n.name not in positions and types.get(n.output[0]) == onnx.TensorProto.FLOAT16:
            for a in n.attribute:
                if a.name == "to" and a.i == onnx.TensorProto.FLOAT:
                    a.i = onnx.TensorProto.FLOAT16
                    fixed += 1
    print(f"{fixed} casts now give float16")
    print(f"{skip_round_trips(half)} detours through float16 taken out")
    # LayerNormalization's mean and spread outputs are float32 by definition: unused ones go,
    # used ones keep their float32 type.
    used = {i for n in half.graph.node for i in n.input} | {o.name for o in half.graph.output}
    vi = {v.name: v for v in half.graph.value_info}
    for n in half.graph.node:
        if n.op_type == "LayerNormalization":
            for k in range(1, len(n.output)):
                if n.output[k] and n.output[k] not in used:
                    n.output[k] = ""
                elif n.output[k] in vi:
                    vi[n.output[k]].type.tensor_type.elem_type = onnx.TensorProto.FLOAT
            while len(n.output) > 1 and not n.output[-1]:
                n.output.pop()
    onnx.checker.check_model(half)
    for v in list(half.graph.input) + list(half.graph.output):
        if v.type.tensor_type.elem_type != onnx.TensorProto.FLOAT:
            raise SystemExit(f"{v.name} isn't float32 any more (keep_io_types)")
    onnx.save(half, str(DST))
    print(f"{SRC.name}: {SRC.stat().st_size / 2**20:.0f} MB -> {DST.name}: {DST.stat().st_size / 2**20:.0f} MB")

    pics = pictures()
    full, small = run_all(SRC, pics), run_all(DST, pics)
    rows = []
    for (name, _), (a, ms32), (b, ms16) in zip(pics, full, small):
        if a.shape != b.shape or not np.isfinite(b).all():
            raise SystemExit(f"{name}: the half-precision model gave {b.shape} with odd values")
        corr = float(np.corrcoef(a, b)[0, 1])
        rel = float(np.abs(a - b).max() / max(np.abs(a).max(), 1e-6))
        row = {"picture": name, "correlation": corr, "maxRelativeDiff": rel, "fp32CpuMs": ms32, "fp16CpuMs": ms16}
        if ARGS.mask:
            # (The app uses the mask, not the logits: compared as it is used. Logit 0 = half.)
            pa, pb = 1 / (1 + np.exp(-a.clip(-60, 60))), 1 / (1 + np.exp(-b.clip(-60, 60)))
            union = np.logical_or(a > 0, b > 0).sum()
            row["correlation"] = corr = float(np.corrcoef(pa, pb)[0, 1]) if pa.std() > 1e-4 else float(np.abs(pa - pb).max() < 0.01)
            row["iou"] = float(np.logical_and(a > 0, b > 0).sum() / union) if union > 100 else 1.0
            if row["iou"] < MIN_IOU:
                raise SystemExit(f"{name}: the half-precision mask covers another area (IoU {row['iou']:.4f}, need {MIN_IOU})")
        rows.append(row)
        print(f"  {name}: correlation {corr:.6f}, max relative difference {rel:.4f}" + (f", IoU {row['iou']:.5f}" if ARGS.mask else ""), flush=True)
    worst = min(r["correlation"] for r in rows)
    print(f"worst correlation {worst:.6f} over {len(rows)} pictures")
    if len(rows) < 3 or worst < MIN_CORR:
        raise SystemExit(f"the half-precision model doesn't match the fp32 one (need correlation >= {MIN_CORR} on every picture)")
    made = {"source": SRC.name, "sourceSha256": sha256(SRC), "fp16": True, "keepIoTypes": True, "side": SIDE,
            "check": {"against": "the fp32 model (ONNX Runtime, processor)", "minCorrelation": MIN_CORR, **({"minIoU": MIN_IOU} if ARGS.mask else {})},
            "worstCorrelation": worst, "pictures": rows, "onnxruntime": ort.__version__,
            "sizeBytes": DST.stat().st_size, "sha256": sha256(DST)}
    DST.with_suffix(".json").write_text(json.dumps(made, indent=2))


if __name__ == "__main__":
    main()
