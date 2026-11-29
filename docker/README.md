# VertiStage containers

| Image | Purpose |
|---|---|
| `headless-worker/` | `vertistage-cli` + FFmpeg + verified yt-dlp: live reframing servers and batch processing |
| `model-forge/` | Exports person detectors to ONNX and writes `models-manifest.json` with SHA-256 |

## Headless worker

```bash
docker build -f docker/headless-worker/Dockerfile -t vertistage-worker .
docker run --rm vertistage-worker info
```

Release builds publish `ghcr.io/isaacmateosv/vertistage/vertistage-worker:<version>` (see
`.github/workflows/release.yml`).

### Live

`docker compose -f docker/docker-compose.yml up live` starts an SRT listener on UDP 9000.
Push your camera, encoder or OBS to `srt://<host>:9000`; the vertical feed is served on UDP
9710 — in OBS add a *Media Source* with `srt://<host>:9710?mode=caller`.

Edit `docker/profiles/live.vertistage.json` (or create one in the desktop app with **Export
Profile**) to set the Red Zone, preset and model.

### Batch

Put one `URL [START [END]]` or `/work/<file>` per line in `docker/work/urls.txt`, then:

```bash
docker compose -f docker/docker-compose.yml run --rm batch
```

Clips and `batch-report.json` land in `docker/output/`. If the run is interrupted, add
`--resume` to the command to continue where it stopped.

### Models

Without a model the profiles use fixed framing (`"model": "none"`). To enable AI tracking,
export models with the forge (below) into `docker/models/` and set `detector.model` to an id
from `models-manifest.json` (for example `yolo11n`).

## Model forge

```bash
docker build -t vertistage-model-forge docker/model-forge
docker run --rm -v "$PWD/docker/models:/out" vertistage-model-forge
# or: docker compose -f docker/docker-compose.yml run --rm --profile tools forge
```

Defaults export `yolo11n` and `yolo11s` with a dynamic input size and `yolo11n-320` with a static
320×320 input (fastest on CoreML / the Apple Neural Engine). Pass `--models` to choose, e.g.
`--models yolo11n,yolo11m@640`, and `--base-url https://…` to fill download URLs for
publishing. Every model is test-run with ONNX Runtime before it is listed.

Ultralytics YOLO weights are licensed **AGPL-3.0**. Check that the licence fits how you
distribute VertiStage before publishing exported models.
