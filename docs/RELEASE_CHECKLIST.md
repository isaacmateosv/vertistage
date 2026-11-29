# Release checklist

Everything below needs a person (decisions, credentials) or hardware that automated tests
cannot reach. Work through it before the first public release.

## 1. Decisions (made)

- [x] **Licence:** PolyForm Noncommercial 1.0.0 for the main code (no commercial licences
      offered), GPL-2.0-or-later for `obs-plugin/`, AGPL-3.0-or-later for `docker/model-forge/` —
      see [LICENSING.md](../LICENSING.md). Copyright "VertiStage contributors", orchestrated by
      isaacmateosv.
- [x] **Detection models:** bring your own; VertiStage never distributes model weights.
- [x] **Repository:** github.com/isaacmateosv/vertistage (update endpoint, GHCR image, model URLs).
- [x] **FFmpeg:** an LGPL build made by `scripts/build-ffmpeg.sh` (latest stable FFmpeg at release
      time) ships as `vertistage-ffmpeg` / `vertistage-ffprobe`; users can switch to a system
      FFmpeg in Settings.
- [ ] Before each release: `python3 scripts/third-party-licenses.py` (CI enforces it) and a glance
      at the summary table for new licence types.

## 2. Credentials (GitHub repository settings)

| Secret / variable | Purpose |
|---|---|
| `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY` | Developer ID signing |
| `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | Notarization |
| `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | Updater signatures (`pnpm tauri signer generate`) |
| variable `TAURI_UPDATER_PUBKEY` | Updater public key baked into release builds |

Without `APPLE_CERTIFICATE` the macOS app is ad-hoc signed (`scripts/release-config.mjs`:
hardened runtime off, not notarized): it runs on Apple Silicon, and users confirm the first
launch under Privacy & Security → **Open Anyway** (documented in the user manual).

Optional: a Windows code-signing certificate (configure `bundle.windows` signing), and an
Apple team for the CoreMediaIO virtual camera (`apps/virtual-camera/macos/README.md`).

## 3. Manual QA

Run on an **Apple Silicon Mac** (Tier 1), plus one Windows and one Linux machine.

### Cameras
- [ ] Built-in / USB webcam: Start Preview → macOS asks for camera access once → picture appears.
- [ ] DSLR through its webcam utility (e.g. Canon EOS Webcam Utility): warm-up black frames are
      skipped; unplugging and replugging reconnects automatically.
- [ ] iPhone Continuity Camera and an HDMI capture card.

### Framing and tracking
- [ ] Draw / move / resize the Red Zone; the green frame stays inside it at every aspect ratio.
- [ ] Import a YOLO model (Pro → AI Engine); people inside the Red Zone get boxes, people outside
      never do; check Activity Monitor for CoreML/ANE use.
- [ ] Click Person to Lock, Pick Outfit Color (subject leaves and returns), Set Home Anchor,
      Auto, Reset to Center.
- [ ] Gimbal sliders change the response curve and the live motion; presets apply.

### Outputs and OBS
- [ ] Syphon into OBS 32+ (macOS), Spout2 (Windows), v4l2loopback (Linux), local SRT everywhere.
- [ ] Connect to OBS (1-Click Setup) with and without a WebSocket password.
- [ ] Start/stop live output while the preview keeps running; recording files play back.

### Online and batch
- [ ] Install the resolver; load a YouTube VOD, trim In/Out, export; load a live stream and go live.
- [ ] Batch: several clips + files, pause/resume, quit mid-run → reopen → resume interrupted
      items; `batch-report.json` is correct; nothing is overwritten.

### App behaviour
- [ ] Close the window during live output → keeps running in the menu bar / tray; Quit stops it.
- [ ] Notifications (export done, batch finished, source lost) respect the Settings toggle.
- [ ] Settings → Uninstall removes every listed folder, macOS permissions and the app (bundle,
      Windows uninstaller, Linux package/AppImage); exported videos only when ticked.
- [ ] User manual and About open from the header and the tray; updates check (release build).

## 4. Release

1. Bump `version` in `Cargo.toml` (`[workspace.package]`), commit, tag `vX.Y.Z`, push the tag.
2. `release.yml` builds macOS (arm64, x86_64), Windows and Linux installers into a **draft**
   release, adds `SHA256SUMS` and `latest.json`, and pushes the worker image to GHCR.
3. Install the drafts on clean machines, then publish the release.
