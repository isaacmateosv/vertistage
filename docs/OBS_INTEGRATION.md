# Connecting VertiStage to OBS Studio

VertiStage produces a vertical feed; OBS composes, streams and records it. Pick the output that
suits your computer, then let VertiStage create the OBS source for you.

## Recommended outputs

| Computer | Output | Latency | OBS source |
|---|---|---|---|
| macOS | **Syphon** | none (GPU texture) | *Syphon Client* → server **VertiStage Live** |
| Windows | **Spout2** | none (GPU texture) | *Spout2 Capture* (free [OBS Spout2 plugin](https://github.com/Off-World-Live/obs-spout2-plugin)) |
| Linux | **v4l2loopback** | one frame | *Video Capture Device (V4L2)* → **VertiStage Camera** |
| Any | **Local SRT** | ~20–80 ms | *Media Source* (no plugin needed) |
| Any | **OBS Plugin (shared memory)** | none | *VertiStage Live (shared memory)* (build `obs-plugin/`) |

Use OBS 32 or newer on macOS: older Syphon builds publish blank frames to OBS's Metal renderer,
which is why VertiStage bundles a recent Syphon.framework.

## One-click setup

1. In OBS: **Tools → WebSocket Server Settings** → *Enable WebSocket server*. Note the port
   (4455) and password.
2. In VertiStage, enable an output OBS can read (Syphon, Spout2, v4l2loopback, OBS Plugin or
   Local SRT) and click **Connect to OBS (1-Click Setup)**. Enter the password if asked; it is
   kept in memory for this session only.

VertiStage connects with OBS WebSocket v5, creates a **VertiStage Live** input of the right
kind in the current scene (or reuses an existing one) and fits it to the canvas. Host and port
are under **Settings → OBS WebSocket**.

CLI equivalent:

```bash
VERTISTAGE_OBS_PASSWORD=secret vertistage-cli run -i camera:native:0 --syphon --obs
```

## Manual setup

### Syphon (macOS)
OBS → **+** → *Syphon Client* → Server: `VertiStage Live`. Tick *Allow transparency* off.

### Spout2 (Windows)
Install the Spout2 OBS plugin, then OBS → **+** → *Spout2 Capture* → Sender: `VertiStage Live`.

### v4l2loopback (Linux)
Create the device once (needs root):

```bash
sudo modprobe v4l2loopback devices=1 video_nr=10 card_label="VertiStage Camera" exclusive_caps=1
```

Pick `/dev/video10` as the VertiStage output, then OBS → **+** → *Video Capture Device (V4L2)*
→ **VertiStage Camera**. To persist across reboots, add the module options to
`/etc/modprobe.d/v4l2loopback.conf` and `v4l2loopback` to `/etc/modules-load.d/`.

### Local SRT (any OS)
VertiStage listens on `127.0.0.1:9710` by default. OBS → **+** → *Media Source* → untick
*Local File* → Input:

```
srt://127.0.0.1:9710?mode=caller&latency=20000
```

Set *Network Buffering* to 0–1 MB and tick *Use hardware decoding when available*. To feed OBS
on another machine, set the SRT listen address to `0.0.0.0` (Pro → Outputs) and use that
computer's IP address in the URL.

### MPEG-TS over UDP / RTMP
Pro → Outputs → add *MPEG-TS over UDP* (`HOST:PORT`) or *RTMP* (a server URL including the
stream key, which is stored only in your local settings). RTMP pushes directly to a platform
or an RTMP server without OBS.

## Vertical canvas settings

For TikTok, Instagram and YouTube Shorts live streams:

* OBS → **Settings → Video**: Base and Output resolution **1080×1920**, 30 or 60 FPS.
* Match VertiStage's output: Pro → Encoding → *Resolution 1080p*.
* Keep the VertiStage source at the full canvas; overlays (logos, lower thirds) go above it.

## Troubleshooting

| Symptom | Fix |
|---|---|
| Syphon source is black | Update OBS (32+) and VertiStage; make sure live output is running (red **On Air** LED). |
| *Connect to OBS* fails with an authentication error | Re-enter the WebSocket password; check the port in Settings. |
| *Connect to OBS* cannot connect | OBS is closed, or its WebSocket server is disabled or on another port/host. |
| SRT picture stutters | Raise `latency` in the OBS URL (e.g. `latency=80000`) and VertiStage's SRT latency. |
| Spout2 source missing in OBS | Install the Spout2 plugin, or use Local SRT. |
| `/dev/video10` missing | Load the `v4l2loopback` module (see above). |
