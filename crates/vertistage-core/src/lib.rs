//! # vertistage-core
//!
//! The GUI-free engine behind VertiStage. Everything that decides *what the vertical frame
//! shows* lives here, so the desktop app, the headless CLI and the Docker worker share a single
//! implementation:
//!
//! * capture abstractions and the URL media resolver,
//! * ONNX inference, multi-object tracking and subject locking,
//! * the Dual-Frame ROI math and the virtual gimbal,
//! * offline export and the persistent batch queue.
//!
//! ## Dual-Frame ROI model
//!
//! Every frame is reasoned about in three layers:
//!
//! 1. **Input canvas** — the full `W × H` source frame, whatever its resolution or aspect.
//! 2. **Red Zone** — the horizontal stage / tracking ROI. It is stored *normalized*
//!    (`0.0..=1.0`) so one profile fits 720p, 1080p and 4K sources alike, and detections whose
//!    box centre falls outside it are ignored.
//! 3. **Green viewport** — the 9:16 (or 4:5, 3:4, 1:1) virtual-gimbal crop with
//!    `crop_h = red_h` and `crop_w = round_even(red_h × aspect)`, clamped horizontally to
//!    `[red_x, red_x + red_w − crop_w]`.
//!
//! ## Module map
//!
//! | Module | Responsibility |
//! |---|---|
//! | [`geometry`] | normalized Red Zone, even-sized viewport, pan rails |
//! | [`frame`] / [`render`] | shared frames; sub-pixel crop + scale to the output size |
//! | [`gimbal`] | dead zone, PID + feed-forward, speed/acceleration limits, hard snap |
//! | [`scene_cut`] | histogram + thumbnail hard-cut detector |
//! | [`color`] | HSV outfit ranges, eyedropper, appearance signatures |
//! | [`detect`] | letterbox, YOLO decoding + NMS, Red Zone masking, ONNX Runtime backend |
//! | [`track`] | ByteTrack-style multi-object tracking with persistent ids |
//! | [`subject`] | auto / click-to-lock (re-ID) / outfit-colour lock, fallback policies |
//! | [`analyzer`] | per-frame pipeline producing [`target::TargetState`]; render-rate viewport driver |
//! | [`target`] | `TargetState` and lock-free latest-value slots between threads |
//! | [`profile`] / [`presets`] | versioned `.vertistage.json` profiles, one-click presets |
//! | [`schema`] / [`fsutil`] | schema-version migrations, atomic file writes |
//! | [`media`] / [`net`] | URL validation, FFmpeg probe/decode/encode, yt-dlp resolver, cache, verified downloads |
//! | [`source`] | cameras, files, streams, online links; reconnecting latest-frame grabber |
//! | [`export`] / [`overlay`] | offline vertical export (+ debug overlay video) |
//! | [`models`] | ONNX model store, SHA-256-verified downloads, detector factory |
//! | [`batch`] / [`wakelock`] | persistent BatchQueueEngine (retries, prefetch, naming, report); OS wake lock |
//! | [`live`] | three-thread live pipeline, `FrameSink`, threaded sinks, recorder, telemetry |

#![forbid(unsafe_code)]

pub mod analyzer;
pub mod batch;
pub mod build_info;
pub mod color;
pub mod detect;
pub mod export;
pub mod frame;
pub mod fsutil;
pub mod geometry;
pub mod gimbal;
pub mod live;
pub mod media;
pub mod models;
pub mod net;
pub mod overlay;
pub mod paths;
pub mod presets;
pub mod profile;
pub mod render;
pub mod scene_cut;
pub mod schema;
pub mod source;
pub mod subject;
pub mod target;
pub mod track;
pub mod wakelock;
