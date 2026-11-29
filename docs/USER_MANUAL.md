# VertiStage User Manual

VertiStage turns any wide video — a camera, a phone, a capture card, a video file, an online
video or a live stream — into a smooth **vertical 9:16 video** that follows your speaker or
performer like a camera operator would. Send it live to OBS Studio, or export vertical clips one
at a time or overnight in a batch.

---

## 1. Quick start (2 minutes)

1. **Pick a source.** In the left panel choose **Camera**, **Online Link** or **Local File**, then
   select your device, paste a link or drop a file. For cameras and live streams, press
   **Start Preview**.
2. **Draw the Red Zone.** Drag the red rectangle on the big picture so it covers the stage —
   leave out the audience and banners. Use **Full Frame**, **Stage Crop** or **Close-Up** for a
   quick start.
3. **Choose a preset** that matches your event: *Stage Speaker*, *Live Band*, *Desk / Podcast*,
   *Fast Action* or *Edited Video*.
4. **Lock onto your subject** (optional). VertiStage follows the main person automatically. To
   follow someone specific, use the tool buttons on the left edge of the picture: **Lock**
   (Click Person to Lock) and click them, or **Outfit** (Pick Outfit Color) and click their
   clothing. **Auto** releases the lock; **Center** (Reset to Center) glides back to the middle.
5. **Go.** For live sources click **Start Live Output (OBS)**; for files and online videos click
   **Export Vertical Video** or **+ Add to Queue**.

The green rectangle shows exactly what your vertical video contains; the panel on the right shows
the final picture.

---

## 2. How the Red Zone and the Green Frame work

| Layer | What it is |
|---|---|
| **Wide picture** | Everything your camera or video shows. |
| **Red Zone** | The area where VertiStage looks for people and may move the vertical frame. Nobody outside it is ever tracked. |
| **Green Frame** | The vertical 9:16 window. It is as tall as the Red Zone and glides left and right inside it to keep your subject centred. |

* **Zoom with the Red Zone height.** A taller Red Zone gives a wider vertical shot; a shorter
  one zooms in.
* **Width sets the travel.** The Green Frame never leaves the Red Zone, so a narrow Red Zone
  keeps the shot close to the centre of the stage.
* **Profiles remember everything** — Red Zone, preset, colour lock, output settings — and work
  on any resolution (720p, 1080p, 4K), because positions are stored as fractions of the picture.

Other aspect ratios (**4:5**, **3:4**, **1:1**) are in the framing section.

---

## 3. Connecting your camera

VertiStage lists every camera the computer sees under **Camera**. Click the refresh button
after plugging something in.

### Canon EOS M50 (and other Canon, Sony, Nikon cameras) over USB
1. Install the manufacturer's webcam utility (Canon **EOS Webcam Utility**, Sony **Imaging Edge
   Webcam**, Nikon **Webcam Utility**).
2. Connect the camera by USB, set it to movie mode and switch it on.
3. Select **EOS Webcam Utility** (or similar) in VertiStage.

The first seconds can show a blank or "camera not detected" image while macOS negotiates access
with the camera; VertiStage waits for real video and reconnects automatically. If it never
appears, quit Canon/Sony/Nikon desktop apps that may hold the camera, and on macOS close
**Image Capture** and **Photos** too.

**Best quality:** use the camera's *clean HDMI* output with a capture card (see below).

### iPhone
* **Continuity Camera (macOS 13+):** put the iPhone near the Mac on the same Apple ID with Wi-Fi
  and Bluetooth on. It appears as *“iPhone Camera”*. A stand in landscape works best.
* **Camo, EpocCam, Iriun, Webcam Plus:** install the phone app and its Mac/PC companion; choose
  its virtual camera in VertiStage. Many of these apps also offer an RTSP or SRT address — paste
  it under **Online Link** for lower latency over Wi-Fi.

### Android
* **Android 14+ USB webcam mode:** connect by USB, choose *Webcam* in the USB notification and
  select the phone in VertiStage — no app needed.
* **DroidCam, IP Webcam, Iriun, Larix Broadcaster:** use their virtual camera, or paste the
  RTSP / SRT / MJPEG address the app shows (for example `rtsp://192.168.1.20:8554/live`).

### HDMI capture cards
Elgato Cam Link, ATEM Mini and generic USB HDMI dongles show up as cameras. Set the camera or
switcher output to 1080p30/60 for the best results.

---

## 4. Online videos and live streams

Under **Online Link**, paste a YouTube, Twitch, Vimeo, Facebook, Kick or X link — or a direct
`.mp4`, `.m3u8` (HLS), `.mpd` (DASH), `rtsp://`, `srt://` or `rtmp://` address — and press
**Load**. VertiStage shows the title, thumbnail and a **LIVE** badge for live streams.

The first time, VertiStage offers **Install Online Link Resolver** (yt-dlp). Click it once;
**Update Resolver** (Pro mode → Online & network) keeps it working when sites change.

* **Videos (VOD):** set **In** and **Out** on the timeline to keep only the part you want — for
  example a 60-second highlight of a two-hour service. Only that part is downloaded. Then
  **Export Vertical Video** or **Add Clip to Batch Queue** (add several clips from the same
  video one after another).
* **Live streams:** click **Start Preview**, then **Start Live Output (OBS)** to reframe the
  broadcast live into OBS — for example to restream a horizontal YouTube Live as a vertical
  TikTok or Instagram Live. If the stream's address expires, VertiStage fetches a fresh one
  automatically.
* **Private or unlisted streams you own:** in Pro mode, choose a browser to borrow sign-in
  cookies from for this session. They are never saved to profiles, queues or logs.

Only reframe content you have the right to use.

---

## 5. Overnight and multi-clip batch queue

1. Open the **Batch** tab (the queue drawer at the bottom opens with it).
2. Drop several video files, or paste a list of links — one per line, optionally with times:

   ```
   https://www.youtube.com/watch?v=abc 00:10:00-00:11:00
   https://www.youtube.com/watch?v=abc 00:45:00 00:46:30
   https://vimeo.com/123456
   ```

3. Pick the **output folder** and the **profile** to apply (your current studio settings are
   used if you don't pick one).
4. Leave **Keep computer awake** on and click **Start Queue**.

Each item shows its own progress. One video is processed at a time by default, while the next
online video downloads in the background. Failed downloads are retried automatically, broken
items are skipped, and nothing ever overwrites an existing file (`clip.mp4`, `clip_1.mp4`, …).
When the queue finishes you get a notification and a `batch-report.json` in the output folder.

If the computer restarts mid-queue, VertiStage offers to **resume** the unfinished items.

---

## 6. Connecting to OBS Studio

Click **Connect to OBS (1-Click Setup)**. VertiStage connects to OBS's built-in WebSocket server
(OBS → *Tools → WebSocket Server Settings*: enable it; enter the password in VertiStage if one is
set) and adds a **VertiStage Live** source to your current scene, scaled to fit the canvas.

| Your computer | Recommended output | In OBS |
|---|---|---|
| macOS | **Syphon** (zero copy, no delay) | *Syphon Client* source → **VertiStage Live** |
| Windows | **Spout2** (zero copy) | *Spout2 Capture* (install the free Spout2 plugin) |
| Linux | **v4l2loopback** | *Video Capture Device (V4L2)* → **VertiStage Camera** |
| Any | **Local SRT** (no plugins) | *Media Source* → untick *Local File* → `srt://127.0.0.1:9710?mode=caller&latency=20000` |

**Tip:** for TikTok/Reels/Shorts streaming, set the OBS canvas to 1080×1920
(*Settings → Video*).

On Linux, create the virtual camera once:
`sudo modprobe v4l2loopback devices=1 video_nr=10 card_label="VertiStage Camera" exclusive_caps=1`.

---

## 7. Pro tuning guide

Switch to **Pro Mode** in the top bar to see every setting.

* **AI tracking model:** VertiStage needs a detection model to follow people. On first run the
  sidebar shows an **AI tracking** card: click **Download** to fetch YOLOX-Nano (3.7 MB, by
  Megvii, Apache-2.0 licence). It is checked against a fixed SHA-256 fingerprint and selected
  automatically. Pro mode → AI Engine also offers the larger, more accurate YOLOX-Tiny (20 MB) and
  lets you import your own `.onnx` file. Without a model the Green Frame stays centred in the Red
  Zone (fixed framing).
* **AI Engine:** model, hardware (*Auto* picks CoreML on Apple Silicon, DirectML or CUDA on
  Windows), input size (320 is fastest; 640 finds small, distant people), analysis rate and
  confidence. Raise *confidence* if empty chairs or posters get tracked.
* **Gimbal physics:**
  * *Dead zone* — how far the subject may move before the frame follows (bigger = calmer).
  * *Smoothing / Kp* — how quickly the frame catches up (smaller = smoother, more lag).
  * *Feed-forward* — anticipates walking subjects so they don't drift off-centre.
  * *Max pan speed* and *acceleration* — cap whip pans after a false detection.
  * *Scene-cut sensitivity* — for edited videos and multi-camera switchers: the frame jumps to
    the subject after a cut instead of panning across it.
* **Subject lock & fallback:** HSV ranges for the outfit lock, minimum colour coverage, how long
  to hold the shot when the subject disappears, and what to do next (stay, return to centre,
  switch to the next person, or go to your **home anchor** — set it by clicking the podium).
* **Encoding & output:** resolution (720×1280, 1080×1920, 2160×3840), frame-rate cap, hardware
  encoder (VideoToolbox, NVENC, VA-API, x264), bitrate, audio passthrough and audio delay.
* **Telemetry HUD:** capture FPS, AI time, render time, output FPS and dropped frames. If the AI
  time is high, lower the input size or analysis rate; if render time is high, lower the output
  resolution.
* **Profiles:** **Export Profile** saves everything as a `.vertistage.json` file (for example
  `Sunday_Main_Camera.vertistage.json`); **Import Profile** restores it on any computer.

---

## 8. Permissions and troubleshooting

**macOS**
* *"Apple could not verify VertiStage" on first launch:* builds made without an Apple Developer
  ID are signed locally but not notarized. Open System Settings → Privacy & Security, scroll
  down to the VertiStage message and click **Open Anyway** (on macOS 13 and 14 you can also
  Control-click the app → **Open**). macOS remembers the choice for that copy of the app.
* *Camera is black or missing:* System Settings → Privacy & Security → **Camera** → enable
  VertiStage. Then quit and reopen VertiStage.
* *iPhone doesn't appear:* same Apple ID, Wi-Fi and Bluetooth on, iPhone locked and in landscape
  near the Mac; or connect it with a cable.
* *Phone apps on Wi-Fi don't connect:* allow **Local Network** access for VertiStage in Privacy
  & Security.
* *OBS shows a blank Syphon source:* update OBS to 32 or newer and VertiStage to the latest
  version; or use the Local SRT output.

**Windows**
* *Camera in use:* close other apps using the camera (Teams, Zoom, the Camera app).
* *Camera blocked:* Settings → Privacy & security → **Camera** → allow desktop apps.
* *OBS has no Spout2 source:* install the Spout2 OBS plugin, or use Local SRT.

**Everywhere**
* *Online link fails:* click **Update Resolver** (sites change often), check the link in a
  browser, then try again. Live streams that just ended can't be reframed live.
* *Export is slow:* exports use the hardware encoder automatically; close other heavy apps and
  keep the batch to one item at a time. Without a hardware encoder VertiStage falls back to the
  OpenH264 software encoder of its bundled FFmpeg.
* *Need a newer or different FFmpeg?* VertiStage ships its own FFmpeg and each update brings the
  newest version. To use one you installed yourself (for example with x264), turn on
  **Settings → Use the FFmpeg installed on this computer**.
* *Where are my files?* Click **Show** in the notification after an export, or the folder
  icon next to a finished batch item.

---

## 9. Uninstalling VertiStage

Open **Settings** (the sliders icon in the top bar) → **Uninstall VertiStage…**, or choose
**Uninstall VertiStage…** in the menu-bar / tray menu.

VertiStage shows exactly what it will delete, then removes:

* your settings, profiles, imported models, the online link resolver and the batch queue;
* caches, temporary downloads and logs;
* the app's web view storage, saved window state and preferences;
* on macOS, the camera and microphone permissions you granted;
* the app itself (on Windows through its uninstaller; for the Linux package you are asked for
  your administrator password).

Two choices are yours:

* **Also delete my exported videos and recordings** removes the `VertiStage` folder in your
  Videos folder. It is off by default — videos you saved anywhere else are never touched.
* **Remove the VertiStage source from OBS** deletes the source VertiStage added to your OBS
  scenes, if OBS is open.

Live output, exports and the batch queue are stopped first. When everything is removed,
VertiStage shows a summary (listing anything it could not delete) and quits.
