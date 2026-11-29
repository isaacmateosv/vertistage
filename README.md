<p align="center">
  <img src="assets/icon.svg" width="128" height="128" alt="VertiStage icon">
</p>

# VertiStage

**Real-time, online and batch AI vertical reframing studio.** VertiStage takes any wide video
source — cameras, DSLRs, phones, capture cards, local files, online videos and live streams —
lets you draw a **Red Zone** around the stage, and keeps your subject centred in a smooth,
gimbal-like **9:16 Green Frame**. The vertical feed goes straight to OBS Studio (Syphon, Spout2,
v4l2loopback, local SRT), or it exports trimmed vertical clips one at a time or as an overnight
batch queue.

* **Live:** camera → AI tracking → 60 FPS vertical output into OBS with zero-copy texture sharing.
* **Online:** paste a YouTube/Twitch/Vimeo/HLS/RTSP/SRT link; reframe live streams in real time or
  trim and export VOD highlights.
* **Batch:** queue files and links (with in/out times) and let it run overnight — resumable,
  retried, never overwriting, with a JSON report.
* **Simple mode** for operators, **Pro mode** for engineers: AI engine, gimbal physics with a live
  response curve, outfit-colour lock, encoding, outputs, network and batch tuning, telemetry HUD.

## Documentation

| | |
|---|---|
| [User manual](docs/USER_MANUAL.md) | Quick start, cameras, online videos, batch queue, OBS, Pro tuning, troubleshooting (also inside the app) |
| [OBS integration](docs/OBS_INTEGRATION.md) | One-click setup and manual configuration per OS |
| [Camera guides](docs/CAMERA_GUIDES.md) | Canon EOS M50 and other DSLRs, iPhone, Android, capture cards, network cameras |
| [Architecture](docs/ARCHITECTURE.md) | Engine design, threading model, file formats, security model |
| [Contributing](docs/CONTRIBUTING.md) | Setup, checks and code rules |
| [Docker](docker/README.md) | Headless worker (live/batch) and the ONNX model forge |
| [Release checklist](docs/RELEASE_CHECKLIST.md) | Decisions, credentials and manual QA before a public release |

## Repository layout

```
crates/vertistage-core      GUI-free engine (capture, inference, tracking, gimbal, export, batch)
crates/vertistage-outputs   Syphon / Spout2 / v4l2loopback / shared-memory / SRT sinks + OBS WebSocket v5
crates/vertistage-cli       headless `vertistage-cli`
apps/desktop/src-tauri      Tauri v2 desktop shell
apps/desktop/ui             Svelte 5 + Vite + Tailwind frontend
obs-plugin/                 optional OBS source plugin (shared memory)
apps/virtual-camera/macos   CoreMediaIO camera extension (requires Apple signing)
docker/                     headless worker + model forge images
docs/                       user and developer documentation
```

## Development

Prerequisites: [rustup](https://rustup.rs) (the pinned toolchain installs itself), Node.js ≥ 22.12,
pnpm 12, FFmpeg on `PATH`, and the
[Tauri v2 system dependencies](https://v2.tauri.app/start/prerequisites/) for your OS.

```bash
pnpm install          # frontend dependencies + Tauri CLI
pnpm tauri dev        # run the studio with hot reload
cargo test --workspace
pnpm run check        # svelte-check + ESLint + Prettier
pnpm tauri build      # produce installers for the current OS
```

Headless:

```bash
cargo run -p vertistage-cli -- run -i talk.mp4 --start 10:00 --end 11:00 --preset stage-speaker
cargo run -p vertistage-cli -- run -i camera:native:0 --syphon --obs        # live into OBS
cargo run -p vertistage-cli -- batch --urls links.txt --output-dir clips
```

AI tracking needs an ONNX person detector. The app downloads one in a click (*AI tracking* card
in the sidebar, or Pro mode → AI Engine): Megvii's YOLOX-Nano or YOLOX-Tiny (Apache-2.0), fetched
from the official release and verified by SHA-256. You can also import your own `.onnx`
(`docker/model-forge` exports Ultralytics YOLO models). Until a model is installed VertiStage
frames the Red Zone with fixed framing.

## Status

Release builds target macOS 13.4+ (Apple Silicon and Intel), Windows 10/11 x64 and x86_64 Linux
with glibc 2.39+ (Ubuntu 24.04, Debian 13, Fedora 40 or newer).

All six build phases are implemented. They are tested on macOS (Intel, plus an Apple Silicon
cross-check) and in Linux containers; Windows is cross-compiled in CI. Before a public release,
configure the code-signing and updater secrets described in
[docs/RELEASE_CHECKLIST.md](docs/RELEASE_CHECKLIST.md).

## Licence

VertiStage is **source-available and free for non-commercial use** under the
[PolyForm Noncommercial License 1.0.0](LICENSE): personal, hobby, research and educational use,
and use by charities, churches and public institutions, are allowed; commercial use is not. The
OBS plugin is GPL-2.0-or-later and the model forge AGPL-3.0-or-later because of what they link
against, and every third-party component keeps its own licence — see
[LICENSING.md](LICENSING.md) and [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).

Copyright 2026 VertiStage contributors · orchestrated by
[isaacmateosv](https://github.com/isaacmateosv) ([AUTHORS.md](AUTHORS.md)).
