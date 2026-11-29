# CLAUDE.md — VertiStage

Real-time, online and batch AI vertical reframing studio: Rust workspace + Tauri v2 desktop app +
Svelte 5 UI. Apple Silicon macOS is Tier 1; Windows and Linux are supported.

## Workspace map

| Path | Contents |
|---|---|
| `crates/vertistage-core` | GUI-free engine: sources + grabber, URL resolver (yt-dlp), ONNX inference, ByteTrack tracker, subject lock, ROI + gimbal math, scene cuts, export, `BatchEngine`, `LivePipeline` |
| `crates/vertistage-outputs` | Output sinks (Syphon, Spout2, v4l2loopback, shared-memory ring, SRT/UDP/RTMP) + OBS WebSocket v5 client |
| `crates/vertistage-cli` | Headless `vertistage-cli` (`info`, `run`, `batch`, `probe`, `devices`, `resolver`, `profile`, `models`) |
| `apps/desktop/src-tauri` | Tauri v2 shell `vertistage-desktop`: IPC commands (`src/commands`), preview channel, tray, notifications, updater |
| `apps/desktop/ui` | Svelte 5 + Vite 8 + Tailwind v4 frontend: store `src/lib/studio.svelte.ts`, IPC `src/lib/api.ts` + `types.ts`, components in `src/components` |
| `obs-plugin/` | Optional OBS source reading the shared-memory ring (C++/CMake, libobs) |
| `apps/virtual-camera/macos` | CoreMediaIO camera extension (needs Apple signing; not built by default) |
| `docker/` | `headless-worker` (CLI + FFmpeg + yt-dlp), `model-forge` (ONNX export + manifest), compose file |
| `docs/` | `USER_MANUAL.md` (bundled into the app), `ARCHITECTURE`, `OBS_INTEGRATION`, `CAMERA_GUIDES`, `CONTRIBUTING`, `RELEASE_CHECKLIST` |
| `.github/workflows` | `ci.yml` (fmt, clippy, tests on 3 OSes, frontend, e2e, Docker) and `release.yml` (tauri-action, signing, SHA256SUMS, GHCR) |
| `assets/`, `scripts/` | SVG masters + `generate-icons.sh`; `build-syphon.sh`, `fetch-onnxruntime-macos-x64.sh`, `release-config.mjs` |

## Commands (repo root)

```bash
pnpm install                                            # JS deps + Tauri CLI (pnpm 12, Node >= 22.12)
pnpm tauri dev                                          # run the desktop app with hot reload
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test -p vertistage-core <name>                    # single test
pnpm run check                                          # svelte-check + ESLint + Prettier
pnpm run build                                          # frontend production bundle
pnpm tauri build                                        # bundled app (.app/.dmg, .msi/.exe, .deb/.AppImage)
cargo clippy --workspace --all-targets --target aarch64-apple-darwin -- -D warnings   # Apple Silicon check from Intel
cargo run -p vertistage-cli -- run -i clip.mp4 --model none -o out.mp4               # headless export
./scripts/generate-icons.sh                             # after editing assets/*.svg
scripts/build-syphon.sh                                 # Syphon.framework → apps/desktop/src-tauri/Frameworks
scripts/build-ffmpeg.sh <target-triple>                 # LGPL FFmpeg sidecars → apps/desktop/src-tauri/binaries
python3 scripts/third-party-licenses.py                 # regenerate THIRD_PARTY_LICENSES.md after dependency changes
docker build -f docker/headless-worker/Dockerfile -t vertistage-worker .
```

The Rust toolchain is pinned in `rust-toolchain.toml`; rustup installs it automatically. The Tauri
CLI must run from the repo root (`pnpm tauri ...`): it locates `apps/desktop/src-tauri`, and the
before-dev/build hooks run in `apps/desktop/ui`. `VERTISTAGE_HOME=<dir>` isolates app data (tests,
experiments); `VERTISTAGE_LOG=debug` raises logging.

## Architecture invariants — do not break

**Dual-Frame ROI model** (`vertistage-core`):
1. *Input canvas* `W × H` — any source resolution or aspect.
2. *Red Zone* — horizontal stage/tracking ROI. Always stored **normalized `0.0..=1.0`** in
   profiles, queues and manifests; converted to pixels per source so one profile fits 720p/1080p/4K.
   Detection only considers boxes whose centre lies inside it.
3. *Green viewport* — `crop_h = red_h`, `crop_w = round_even(red_h × aspect)` (9:16 default; 4:5,
   3:4, 1:1). Pan rail: `x ∈ [red_x, red_x + red_w − crop_w]`, `y` inside `[red_y, red_y + red_h]`.
   If the zone is narrower than the crop, the crop is width-limited (`crop_w = even(red_w)`,
   `crop_h = round_even(crop_w / aspect)`) and the vertical headroom offset positions it.
   Output dimensions are always even (yuv420 encoders). The UI mirrors this maths in
   `apps/desktop/ui/src/lib/geometry.ts` — change both together.

**Live threading model** (never let a slow stage stall a fast one):
- Capture producer thread → lock-free latest-frame slot (newest frame wins, never a queue).
- AI tracker thread at 20–30 Hz → crops to the Red Zone, infers, publishes `TargetState` atomically.
- 60 FPS render/output thread → gimbal math (< 0.5 ms), crop + scale, push to sinks/preview/recorder.
- Outputs change through `LivePipeline::replace_sinks` (no source restart); old sinks close on the
  caller's thread.

**Code rules** (enforced by workspace lints + clippy.toml):
- No `todo!()`, `unimplemented!()`, `unwrap()`, `expect()`, `panic!()` or `dbg!()` outside tests.
  Runtime loops recover from dropped frames, disconnects, expired URLs and failed jobs with
  structured `tracing` logs and user-facing events.
- Every `unsafe` block carries a `// SAFETY:` comment; platform FFI is `#[cfg(target_os = ...)]`-gated
  with the full implementation (CI compiles each OS).
- Never spawn a shell with user input. `ffmpeg`/`yt-dlp` run via `Command` with argument arrays and
  `--` before URLs. URL schemes are allowlisted (`http`, `https`, `rtsp`, `rtsps`, `srt`, `rtmp`,
  `rtmps`). Cookies/headers/OBS passwords live in memory only — never logged, never serialized.
- Config files (`.vertistage.json`, `queue.json`, batch manifests, `models-manifest.json`) are typed
  serde structs with a `schemaVersion` and migrations.
- IPC: TS mirrors live in `apps/desktop/ui/src/lib/types.ts`. Structs use `rename_all = "camelCase"`;
  tagged enums also need `rename_all_fields = "camelCase"`. Keep both sides in sync.
- UI: Svelte 5 runes only; `pnpm run check` runs with `--fail-on-warnings` (a11y included).
- Licensing: never add GPL-only/AGPL dependencies to the main code or GPL/non-free parts to the
  bundled FFmpeg; regenerate `THIRD_PARTY_LICENSES.md` when dependencies change (CI checks it).

## Phase status

- [x] Phase 1 — workspace, Tauri v2 shell, Svelte UI, icons, CLAUDE.md
- [x] Phase 2 — core CV + virtual gimbal engine
- [x] Phase 3 — inputs, URL resolver, batch queue, CLI
- [x] Phase 4 — output sinks + OBS integration
- [x] Phase 5 — desktop UI (Simple/Pro), batch drawer, tray, notifications
- [x] Phase 6 — Docker, docs, CI/CD

Decisions (2026-11-28): PolyForm Noncommercial 1.0.0 for the main code (no commercial licences),
`obs-plugin/` GPL-2.0-or-later, `docker/model-forge/` AGPL-3.0-or-later; copyright "VertiStage
contributors", orchestrator isaacmateosv; repo github.com/isaacmateosv/vertistage; bring-your-own
detection models; bundled LGPL FFmpeg (`scripts/build-ffmpeg.sh`, latest stable per release).
Still needed for releases: updater signing key and Apple signing secrets.

## Environment notes

- Dev box is an Intel Mac: verify Apple Silicon with `--target aarch64-apple-darwin`; CoreML ANE
  behaviour can only be measured on Apple Silicon (CI `macos-latest`). The x86_64 build loads ONNX
  Runtime dynamically: `scripts/fetch-onnxruntime-macos-x64.sh <dir>` + `VERTISTAGE_ORT_DYLIB`.
- Windows (Spout2, Win32 shared memory) and Linux (v4l2loopback) code is verified only in CI.
- pnpm 12 enforces a minimum release age; `pnpm-workspace.yaml` lists deliberate exclusions.
