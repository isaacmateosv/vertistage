# Licensing

VertiStage is **source-available and free for non-commercial use**. You may read, build, modify
and share the code, but you may not use it for commercial purposes. Licences that restrict the
field of use are not "open source" in the OSI sense, which is why this project calls itself
source-available. No commercial licences are offered.

This page is a summary. The licence texts are what count.

## Which licence covers what

| Part of the repository | Licence | Why |
|---|---|---|
| Everything not listed below: engine, CLI, desktop app, UI, documentation, Docker worker, virtual camera | [PolyForm Noncommercial 1.0.0](LICENSE) | Non-commercial use only |
| [`obs-plugin/`](obs-plugin/) | [GPL-2.0-or-later](obs-plugin/LICENSE) | The plugin links against OBS Studio's libobs (GPL-2.0-or-later), and the GPL does not allow extra restrictions |
| [`docker/model-forge/`](docker/model-forge/) | [AGPL-3.0-or-later](docker/model-forge/LICENSE) | It drives the Ultralytics exporter (AGPL-3.0) |

Each file in the GPL and AGPL parts carries an `SPDX-License-Identifier` header.

Required notice for the main licence:
`Copyright 2026 VertiStage contributors (https://github.com/isaacmateosv/vertistage)`.
Project orchestrator: [isaacmateosv](https://github.com/isaacmateosv) — see [AUTHORS.md](AUTHORS.md).

## What "non-commercial" means here

Under PolyForm Noncommercial 1.0.0 you may use VertiStage:

* for **personal purposes** with no anticipated commercial application — study, experiments,
  hobby projects, private entertainment, religious observance;
* as a **non-commercial organisation**: a charity, an educational institution, a public research
  organisation, a public safety or health organisation, an environmental protection
  organisation or a government institution — whatever its funding.

Using it in a business, to provide paid services (for example reframing clients' videos for a
fee) or to run monetised channels is commercial use and is not permitted. Read the full terms in
[`LICENSE`](LICENSE).

## Third-party software

VertiStage keeps every dependency in a separate, licence-respecting relationship:

| Component | Licence | How it is used |
|---|---|---|
| Rust crates and npm packages compiled into the app and CLI | MIT, Apache-2.0, BSD, ISC, Zlib, MPL-2.0, Unicode, … | Listed with their full licence texts in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md), which ships inside the app (About → Licences) |
| ONNX Runtime | MIT (plus its own third-party notices) | Linked into the engine (loaded as a library on Intel Macs) |
| Syphon.framework (macOS) | BSD-style Syphon licence | Bundled framework for GPU texture sharing |
| **FFmpeg** | **LGPL** (an LGPL-only build: no GPL or non-free components) | Bundled as **separate programs** (`vertistage-ffmpeg`, `vertistage-ffprobe`) that the app runs; never linked into VertiStage |
| dav1d, OpenH264, libsrt + Mbed TLS, OpenSSL (Linux), NVENC/AMF headers | BSD-2-Clause, BSD-2-Clause, MPL-2.0 + Apache-2.0, Apache-2.0, MIT | Built into the bundled FFmpeg programs; HTTPS uses the OS's own TLS on macOS and Windows |
| yt-dlp | Unlicense (public domain) | Downloaded by the user on demand, SHA-256 verified, run as a separate program |
| Detection models | Their own licences | **Not bundled.** The app can download Megvii's YOLOX-Nano / YOLOX-Tiny (Apache-2.0) from the official YOLOX release on request; models you import yourself keep their own licence (Ultralytics YOLO weights, for example, are AGPL-3.0) |
| Docker worker image | Debian packages (FFmpeg, tini, …) under their own licences | Separate programs alongside `vertistage-cli`; sources are available from Debian |

### FFmpeg and your LGPL rights

* The bundled FFmpeg is built from the official source release; the exact version and
  `configure` flags are recorded next to the binaries (`licenses/ffmpeg/BUILD-INFO.txt` in the
  app bundle) and the build scripts are in [`scripts/`](scripts/). The corresponding source is the
  matching release at <https://ffmpeg.org/releases/> (and, for the Windows and Linux builds, the
  build recipes at <https://github.com/BtbN/FFmpeg-Builds>).
* Because VertiStage only runs FFmpeg as a separate program, you can replace the bundled
  binaries with any FFmpeg build you like, or choose **Settings → Use the FFmpeg installed on this
  computer**.
* Each VertiStage release bundles the newest stable FFmpeg available when it is built, and the
  built-in updater delivers new releases.

### Codec patents

Hardware encoders (VideoToolbox, NVENC, AMF, Quick Sync, VA-API) are licensed through your
operating system or GPU vendor. Software encoders and decoders may be covered by patents in some
countries; check the rules that apply to you.

## Contributions

By contributing you agree that your contribution is licensed under the licence of the part you
change (PolyForm Noncommercial 1.0.0 for the main code, GPL-2.0-or-later for `obs-plugin/`,
AGPL-3.0-or-later for `docker/model-forge/`), and you certify the
[Developer Certificate of Origin](https://developercertificate.org/) by signing off your commits
(`git commit -s`).
