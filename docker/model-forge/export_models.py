"""Export person detectors to ONNX for VertiStage and write `models-manifest.json`.

Each requested model is exported with Ultralytics, checked with ONNX Runtime (one inference on
a blank image, output layout validated), hashed with SHA-256 and listed in a manifest the app
and `vertistage-cli models fetch` verify before use.

Model specs:
  yolo11n          dynamic input size (follows the profile's "Input size" setting)
  yolo11n@320      static 320×320 input, id `yolo11n-320` (best for CoreML / the Neural Engine)

Example:
  python export_models.py --models yolo11n,yolo11s,yolo11n@320 --out /out \
      --base-url https://github.com/isaacmateosv/vertistage/releases/download/models-v1
"""

from __future__ import annotations

import argparse
import hashlib
import json
import pathlib
import shutil
import sys

import numpy as np
import onnxruntime as ort
from ultralytics import YOLO

MANIFEST_SCHEMA_VERSION = 1

# SPDX licence of the weights, shown to users before a download.
LICENSES = {
    "yolo11": "AGPL-3.0-only",
    "yolov8": "AGPL-3.0-only",
    "yolo26": "AGPL-3.0-only",
}


def sha256(path: pathlib.Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def license_for(weights: str) -> str:
    for prefix, spdx in LICENSES.items():
        if weights.startswith(prefix):
            return spdx
    raise SystemExit(f"unknown licence for {weights!r}; add it to LICENSES before exporting")


def parse_spec(spec: str) -> tuple[str, int | None]:
    weights, _, size = spec.strip().partition("@")
    if not weights.replace("-", "").replace("_", "").isalnum():
        raise SystemExit(f"invalid model name {weights!r}")
    if size and (not size.isdigit() or int(size) % 32 != 0 or not 128 <= int(size) <= 1280):
        raise SystemExit(f"invalid input size in {spec!r}: use a multiple of 32 in 128..1280")
    return weights, int(size) if size else None


def validate(path: pathlib.Path, size: int) -> None:
    """Runs one inference and checks the output is a YOLO detection head."""
    session = ort.InferenceSession(str(path), providers=["CPUExecutionProvider"])
    (inp,) = session.get_inputs()
    blank = np.zeros((1, 3, size, size), dtype=np.float32)
    (out,) = session.run(None, {inp.name: blank})
    if out.ndim != 3 or out.shape[0] != 1 or min(out.shape[1:]) < 5:
        raise SystemExit(f"{path.name}: unexpected output shape {out.shape}")


def export(weights: str, size: int | None, opset: int, out_dir: pathlib.Path) -> dict:
    model = YOLO(f"{weights}.pt")
    dynamic = size is None
    exported = pathlib.Path(
        model.export(
            format="onnx",
            imgsz=size or 640,
            dynamic=dynamic,
            simplify=True,
            opset=opset,
            nms=False,
            half=False,
        )
    )
    model_id = weights if dynamic else f"{weights}-{size}"
    target = out_dir / f"{model_id}.onnx"
    shutil.move(exported, target)
    validate(target, size or 320)
    kind = "dynamic input size" if dynamic else f"static {size}×{size} input"
    return {
        "id": model_id,
        "file": target.name,
        "sha256": sha256(target),
        "inputSize": size or 320,
        "precision": "fp32",
        "license": license_for(weights),
        "description": f"Ultralytics {weights} person detector, {kind}, ONNX opset {opset}",
        "bytes": target.stat().st_size,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    parser.add_argument("--models", default="yolo11n,yolo11s,yolo11n@320")
    parser.add_argument("--out", type=pathlib.Path, default=pathlib.Path("/out"))
    parser.add_argument("--opset", type=int, default=17)
    parser.add_argument(
        "--base-url",
        default="",
        help="HTTPS prefix where the .onnx files will be published (fills each entry's url)",
    )
    args = parser.parse_args()
    if args.base_url and not args.base_url.startswith("https://"):
        raise SystemExit("--base-url must be an https:// URL")

    args.out.mkdir(parents=True, exist_ok=True)
    entries = []
    for spec in filter(None, args.models.split(",")):
        weights, size = parse_spec(spec)
        entry = export(weights, size, args.opset, args.out)
        if args.base_url:
            entry["url"] = f"{args.base_url.rstrip('/')}/{entry['file']}"
        print(f"exported {entry['id']}: {entry['bytes'] / 1e6:.1f} MB sha256={entry['sha256']}")
        entries.append(entry)

    manifest = {
        "schemaVersion": MANIFEST_SCHEMA_VERSION,
        "models": [{k: v for k, v in e.items() if k != "bytes"} for e in entries],
    }
    (args.out / "models-manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    sums = "".join(f"{e['sha256']}  {e['file']}\n" for e in entries)
    (args.out / "SHA256SUMS").write_text(sums)
    print(f"wrote {args.out / 'models-manifest.json'}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
