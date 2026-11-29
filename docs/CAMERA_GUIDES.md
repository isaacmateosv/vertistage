# Camera guides

VertiStage works with anything the operating system exposes as a camera, plus network streams
(RTSP, SRT, RTMP, HLS). For the best tracking, feed it a steady, well-exposed 1080p picture at
30 or 60 FPS with the whole stage in view.

## Mirrorless and DSLR cameras

### Canon EOS M50 (and most Canon EOS / PowerShot models)
1. Install **EOS Webcam Utility** from Canon's support site and restart the computer.
2. Set the mode dial to **movie**, disable *Auto power off* (Setup menu) and use a dummy battery
   (DR-E12) for long events.
3. Connect by USB and switch the camera on; pick **EOS Webcam Utility** in VertiStage.

Notes:
* The utility streams at 1024×576 on many bodies. For full 1080p, use the camera's **clean HDMI**
  output with a capture card (below): *Menu → HDMI info disp. → Off*.
* For the first few seconds after connecting, the utility sends black or "camera not detected"
  frames. VertiStage waits for a real picture (the status shows *Waiting for the first real
  frame…*) and reconnects automatically if the camera drops.
* Quit Canon's desktop apps (EOS Utility, Image Transfer) — they can hold the camera.

### Sony, Nikon, Fujifilm, Panasonic
Install the maker's webcam software — **Imaging Edge Webcam** (Sony), **Webcam Utility**
(Nikon), **X Webcam** (Fujifilm), **LUMIX Webcam Software** (Panasonic) — or use clean HDMI with
a capture card, which gives the best quality and no USB resolution cap.

Camera settings that help tracking: lock exposure and white balance, shutter at 1/60 (1/50 in
PAL regions), continuous AF with face/eye detection, and a focal length that shows the whole
stage — VertiStage does the zooming.

## Phones

### iPhone
* **Continuity Camera** (macOS 13+, iPhone XR or newer): same Apple ID, Wi-Fi and Bluetooth on,
  iPhone locked, in landscape near the Mac (a MagSafe mount is ideal). It appears as
  *“iPhone Camera”*. Center Stage can be left off — VertiStage frames the shot itself.
* **Camo, EpocCam, Iriun, Webcam Plus**: install the iPhone app and its desktop companion; pick
  the virtual camera. Many apps also offer RTSP or SRT — paste that address under **Online
  Link** for lower latency over Wi-Fi.

### Android
* **USB webcam mode** (Android 14+): connect by USB → tap the USB notification → *Webcam*. The
  phone appears as a regular camera.
* **DroidCam, IP Webcam, Iriun, Larix Broadcaster**: use their virtual camera, or paste the
  stream address they show (for example `rtsp://192.168.1.20:8554/live` or
  `srt://192.168.1.20:9000`) under **Online Link**.

Keep phones on power, disable auto-lock, and use a tripod in landscape.

## HDMI and SDI capture

Elgato Cam Link 4K, ATEM Mini (USB webcam out), Magewell, AVerMedia and generic USB HDMI
dongles appear as cameras. Set the camera or switcher to **1080p30 or 1080p60**, and choose the
matching *Capture format* in Pro mode if the device offers several.

An ATEM or other switcher already cuts between cameras: use the **Edited Video** preset so the
frame snaps to the subject after each cut instead of panning across.

## Network cameras and encoders

PTZ cameras, NDI-to-SRT bridges, hardware encoders and OBS instances can feed VertiStage over
the network. Paste the address under **Online Link**:

| Protocol | Example |
|---|---|
| RTSP | `rtsp://user:pass@192.168.1.50:554/stream1` |
| SRT (VertiStage calls the encoder) | `srt://192.168.1.60:9000` |
| SRT (encoder calls VertiStage) | `srt://:9000` — VertiStage listens on port 9000 |
| RTMP | `rtmp://192.168.1.70/live/stage` |
| HLS | `https://example.com/live/playlist.m3u8` |

Credentials typed into a stream address are part of the source and are never written to logs
(addresses are redacted).

## Permissions

| OS | Where |
|---|---|
| macOS | System Settings → Privacy & Security → **Camera** (and **Local Network** for Wi-Fi phone apps). VertiStage asks the first time you start a camera preview. |
| Windows | Settings → Privacy & security → **Camera** → *Let desktop apps access your camera*. |
| Linux | Your user needs access to `/dev/video*` (usually the `video` group). |

## Troubleshooting

| Symptom | Fix |
|---|---|
| Camera missing from the list | Click refresh after plugging it in; check the permission above; restart the maker's utility. |
| Black picture for a few seconds | Normal with DSLR utilities — VertiStage waits for real frames. |
| "Camera in use" | Close Zoom, Teams, FaceTime, the Camera app or the maker's desktop app. |
| Low resolution from a DSLR over USB | Use clean HDMI + a capture card. |
| Wi-Fi phone stream stutters | Use 5 GHz Wi-Fi or USB; prefer SRT over RTSP; lower the phone's bitrate. |
