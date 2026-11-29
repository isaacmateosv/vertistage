# Contributing to VertiStage

Thanks for helping! This guide covers the setup, the rules the codebase enforces, and what a
pull request needs.

## Setup

* [rustup](https://rustup.rs) — `rust-toolchain.toml` pins the toolchain; it installs itself.
* Node.js ≥ 22.12 and pnpm 12 (`corepack enable` or a standalone pnpm).
* Tauri v2 [system dependencies](https://v2.tauri.app/start/prerequisites/) for your OS.
* FFmpeg on `PATH` (tests that need it are skipped otherwise).
* Optional: Xcode with the Metal toolchain (`xcodebuild -downloadComponent MetalToolchain`) to
  build Syphon.framework (`scripts/build-syphon.sh`).

```bash
pnpm install
pnpm tauri dev                                         # desktop app with hot reload
cargo run -p vertistage-cli -- info                    # headless engine
```

### Bundled FFmpeg (optional for development)

Development builds use the FFmpeg on your `PATH`. To test with the LGPL build that installers
ship, build it for your platform (needs make, cmake, meson, ninja, pkg-config, nasm and gpg):

```bash
scripts/build-ffmpeg.sh aarch64-apple-darwin      # or x86_64-apple-darwin / x86_64-unknown-linux-gnu
FFMPEG_VERSION=9.1 scripts/build-ffmpeg.sh x86_64-pc-windows-msvc   # Windows, from Linux with mingw-w64
```

The binaries land in `apps/desktop/src-tauri/binaries/` (git-ignored). Release builds bundle them
through `scripts/release-config.mjs`; to try them in a dev build, either let Tauri copy them next
to the app:

```bash
pnpm tauri dev --config '{"bundle":{"externalBin":["binaries/vertistage-ffmpeg","binaries/vertistage-ffprobe"]}}'
```

or point `VERTISTAGE_FFMPEG` / `VERTISTAGE_FFPROBE` at them. `FFMPEG_VERSION` defaults to the
newest release on ffmpeg.org; the other component versions and their hashes are pinned at the top
of the script.

## Checks (run before every pull request)

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
pnpm run check                                         # svelte-check + ESLint + Prettier
pnpm run build
```

On an Intel Mac, also cross-check Apple Silicon:
`cargo clippy --workspace --all-targets --target aarch64-apple-darwin -- -D warnings`.

## Code rules

These are enforced by workspace lints and `clippy.toml`:

* No `todo!()`, `unimplemented!()`, `unwrap()`, `expect()`, `panic!()` or `dbg!()` outside
  tests. Runtime loops recover from dropped frames, disconnects, expired URLs and failed jobs
  with structured `tracing` logs and user-facing events.
* Every `unsafe` block carries a `// SAFETY:` comment; platform FFI is gated with
  `#[cfg(target_os = …)]` and fully implemented (CI compiles each OS).
* Never spawn a shell with user input. Run `ffmpeg` / `yt-dlp` through `Command` with argument
  vectors and `--` before URLs. Only allowlisted URL schemes reach external tools.
* Cookies, headers, passwords and stream keys stay in memory or local settings — never in logs,
  profiles, queues or manifests.
* Config files are typed serde structs with a `schemaVersion` and migrations; geometry is stored
  normalized (`0..=1`).
* Keep the live threading model intact: capture, tracking and rendering communicate only through
  latest-value slots; a slow stage may drop frames but must never block a faster one.
* IPC types: the TypeScript mirrors live in `apps/desktop/ui/src/lib/types.ts`. Tagged enums use
  `rename_all = "camelCase", rename_all_fields = "camelCase"`; update both sides together.

## Licences

* The main code is PolyForm Noncommercial 1.0.0; `obs-plugin/` is GPL-2.0-or-later and
  `docker/model-forge/` is AGPL-3.0-or-later (see [LICENSING.md](../LICENSING.md)). Contributions
  are accepted under the licence of the part they change; sign off commits with `git commit -s`.
* New dependencies must be licence-compatible: permissive (MIT, Apache-2.0, BSD, ISC, Zlib, …) or
  weak copyleft used as a separate unit (MPL-2.0, LGPL as a separate program). Never add a
  GPL-only or AGPL dependency to the main code, and never enable GPL or non-free parts in the
  bundled FFmpeg.
* After changing Rust or UI dependencies, run `python3 scripts/third-party-licenses.py` and
  commit the regenerated `THIRD_PARTY_LICENSES.md` (CI checks it).

## Tests

* Put unit tests next to the code (`#[cfg(test)] mod tests`). Tests may use `unwrap()`.
* Tests that need FFmpeg, a GPU framework or network access must skip cleanly when the
  dependency is missing (print `skipped: …` and return).
* New URL handling, file naming or parsing code needs malicious-input tests.

## Pull requests

* One focused change per pull request, with a description of the user-visible effect.
* Include tests, update docs (`docs/`, `CLAUDE.md`) and the user manual when behaviour changes.
* UI changes: describe or screenshot both Simple and Pro mode.

## Reporting security issues

Please report vulnerabilities privately to the maintainers rather than in a public issue.
