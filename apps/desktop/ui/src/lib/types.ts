// TypeScript mirrors of the Rust IPC types (serde camelCase). Keep in sync with
// `vertistage-core`, `vertistage-outputs` and `apps/desktop/src-tauri/src`.

// ---------------------------------------------------------------------------------------------
// Geometry (vertistage_core::geometry)

/** Normalized rectangle, every value in `0..=1` of the source canvas. */
export interface NormRect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface NormPoint {
  x: number;
  y: number;
}

/** Rectangle in source-canvas pixels. */
export interface RectF {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface Size {
  width: number;
  height: number;
}

export type AspectRatio = "9:16" | "4:5" | "3:4" | "1:1";

// ---------------------------------------------------------------------------------------------
// Profile (vertistage_core::profile and friends)

export type ExecutionProvider =
  "auto" | "coreml" | "metal" | "directml" | "cuda" | "openvino" | "cpu";

export interface DetectorSettings {
  model: string;
  executionProvider: ExecutionProvider;
  inputSize: number;
  maxHz: number;
  confidence: number;
  nmsIou: number;
  classes: number[];
  maxDetections: number;
}

export interface TrackerSettings {
  highThreshold: number;
  lowThreshold: number;
  newTrackThreshold: number;
  matchIou: number;
  lowMatchIou: number;
  tentativeMatchIou: number;
  lostTimeoutMs: number;
  minBoxArea: number;
}

export interface HsvRange {
  hue: number;
  hueTolerance: number;
  satMin: number;
  satMax: number;
  valMin: number;
  valMax: number;
}

export interface ColorLock {
  range: HsvRange;
  minRatio: number;
}

export type AutoStrategy = "largest" | "highestConfidence" | "closestToCenter" | "balanced";

export type FallbackAction =
  "holdPosition" | "returnToCenter" | "switchToNextSubject" | "homeAnchor";

export interface FallbackSettings {
  holdMs: number;
  action: FallbackAction;
  home: NormPoint | null;
}

export interface SubjectSettings {
  autoStrategy: AutoStrategy;
  colorLock: ColorLock | null;
  reidWindowMs: number;
  reidMinSimilarity: number;
  switchMargin: number;
  switchDwellMs: number;
  fallback: FallbackSettings;
}

export interface GimbalParams {
  deadzone: number;
  kp: number;
  ki: number;
  kd: number;
  feedforward: number;
  maxSpeed: number;
  maxAccel: number;
  headroom: number;
  fallbackSpeed: number;
}

export interface SceneCutParams {
  enabled: boolean;
  sensitivity: number;
  cooldownMs: number;
}

export type ScaleQuality = "fast" | "balanced" | "best";
export type EncoderPreference =
  "auto" | "videotoolbox" | "nvenc" | "amf" | "qsv" | "vaapi" | "x264" | "openh264";
export type AudioMode = "passthrough" | "aac" | "none";

export interface OutputSettings {
  width: number;
  fpsCap: number | null;
  scaleQuality: ScaleQuality;
  encoder: EncoderPreference;
  bitrateKbps: number;
  audio: AudioMode;
  audioOffsetMs: number;
}

export interface Profile {
  name: string;
  description: string;
  redZone: NormRect;
  aspect: AspectRatio;
  detector: DetectorSettings;
  tracker: TrackerSettings;
  subject: SubjectSettings;
  gimbal: GimbalParams;
  sceneCut: SceneCutParams;
  output: OutputSettings;
}

export type Preset = "stageSpeaker" | "liveBand" | "deskPodcast" | "fastAction" | "editedVideo";
export type ZonePreset = "fullFrame" | "stageCrop" | "closeUp";

export interface PresetInfo {
  id: Preset;
  label: string;
  description: string;
}

// ---------------------------------------------------------------------------------------------
// Sources, capture and tracking

export interface ClipRange {
  startSec: number;
  endSec: number | null;
}

export type SourceSpec =
  | {
      kind: "camera";
      device: string;
      width?: number | null;
      height?: number | null;
      fps?: number | null;
    }
  | { kind: "file"; path: string; clip?: ClipRange | null; looped?: boolean }
  | { kind: "stream"; url: string }
  | { kind: "online"; url: string; format?: string | null };

export type CaptureStatus =
  | { state: "connecting" }
  | { state: "warmingUp"; source: string }
  | { state: "live"; source: string; width: number; height: number; fps: number }
  | { state: "reconnecting"; attempt: number; delayMs: number; reason: string }
  | { state: "ended" }
  | { state: "failed"; reason: string }
  | { state: "stopped" };

export type LockStatus = "idle" | "locked" | "searching" | "fallback";

/** Canvas pixels: `(x1, y1)` top-left, `(x2, y2)` bottom-right. */
export interface BBox {
  x1: number;
  y1: number;
  x2: number;
  y2: number;
}

export interface TrackedBox {
  id: number;
  bbox: BBox;
  score: number;
  isTarget: boolean;
}

export interface AimPoint {
  x: number;
  y: number;
  vx: number;
  vy: number;
  glide: boolean;
}

export interface SceneCutScore {
  histogram: number;
  thumbnail: number;
  cut: boolean;
}

export interface TargetState {
  seq: number;
  ptsMs: number;
  aim: AimPoint;
  snap: boolean;
  status: LockStatus;
  targetId: number | null;
  confidence: number;
  boxes: TrackedBox[];
  sceneCut: SceneCutScore;
  inferenceMs: number;
  analysisMs: number;
  notice: string | null;
  error: string | null;
}

export interface TelemetrySnapshot {
  captureFps: number;
  analysisHz: number;
  inferenceMs: number;
  analysisMs: number;
  renderMs: number;
  outputFps: number;
  framesOut: number;
  sinkErrors: number;
  reconnects: number;
  lockStatus: LockStatus | null;
  targetId: number | null;
}

/** `live://state` event payload (~15 Hz while a session runs). */
export interface LiveState {
  capture: CaptureStatus;
  telemetry: TelemetrySnapshot;
  frameWidth: number;
  frameHeight: number;
  viewport: RectF | null;
  target: TargetState | null;
}

export type LockCommand =
  | { type: "auto" }
  | { type: "lockAt"; point: NormPoint }
  | { type: "lockTrack"; id: number }
  | { type: "pickColorAt"; point: NormPoint }
  | { type: "lockColor"; lock: ColorLock }
  | { type: "setHome"; point: NormPoint | null }
  | { type: "recenter" };

export interface CaptureDevice {
  id: string;
  name: string;
  backend: "native" | "ffmpeg";
}

// ---------------------------------------------------------------------------------------------
// Media probing and export

export interface MediaInfo {
  width: number;
  height: number;
  fps: number;
  durationSec: number | null;
  frameCount: number | null;
  videoCodec: string;
  audioCodec: string | null;
  rotation: number;
}

export interface QualityOption {
  label: string;
  height: number;
  fps: number | null;
  format: string;
}

export interface OnlineMedia {
  title: string;
  extractor: string;
  uploader: string | null;
  thumbnail: string | null;
  isLive: boolean;
  durationSec: number | null;
  qualities: QualityOption[];
}

export type ProbeResult =
  | { kind: "file"; path: string; info: MediaInfo }
  | { kind: "online"; url: string; media: OnlineMedia }
  | { kind: "stream"; url: string; live: boolean; info: MediaInfo | null };

export interface ExportProgress {
  frames: number;
  totalFrames: number | null;
  percent: number | null;
  fps: number;
  etaSec: number | null;
}

/** `export://event` payload. */
export type ExportEvent =
  | { stage: "download"; percent: number }
  | { stage: "export"; progress: ExportProgress }
  | { stage: "done"; output: string; debugOutput: string | null }
  | { stage: "failed"; error: string }
  | { stage: "cancelled" };

export interface SecretsStatus {
  cookiesFromBrowser: string | null;
  headerNames: string[];
}

// ---------------------------------------------------------------------------------------------
// Batch queue (vertistage_core::batch)

export type BatchSource = { type: "file"; path: string } | { type: "url"; url: string };

export type ItemState =
  | { state: "pending" }
  | { state: "probing" }
  | { state: "downloading"; progressPct: number }
  | { state: "processing"; progressPct: number; fps: number; etaSec: number | null }
  | { state: "completed"; outputPath: string; durationSec: number }
  | { state: "failed"; reason: string; attempts: number }
  | { state: "cancelled" }
  | { state: "interrupted" };

/** A profile file path, or an inline profile. */
export type ProfileRef = string | Profile;

export interface BatchItem {
  id: string;
  source: BatchSource;
  clip: ClipRange | null;
  profile: ProfileRef | null;
  outputName: string | null;
  title: string | null;
  state: ItemState;
  attempts: number;
}

export interface BatchSettings {
  maxWorkers: number;
  prefetch: boolean;
  retries: number;
  backoffSec: number;
  template: string;
  keepAwake: boolean;
  debugOverlay: boolean;
}

export interface QueueDocument {
  schemaVersion: number;
  outputDir: string;
  defaultProfile: ProfileRef | null;
  settings: BatchSettings;
  items: BatchItem[];
}

export interface ReportItem {
  index: number;
  id: string;
  source: string;
  clip: ClipRange | null;
  title: string | null;
  status: string;
  output: string | null;
  durationSec: number | null;
  error: string | null;
  attempts: number;
}

export interface BatchReport {
  schemaVersion: number;
  generatedAt: string;
  outputDir: string;
  total: number;
  completed: number;
  failed: number;
  cancelled: number;
  remaining: number;
  elapsedSec: number;
  items: ReportItem[];
}

/** `batch://event` payload. */
export type BatchEvent =
  | { type: "started" }
  | { type: "itemUpdated"; index: number; item: BatchItem }
  | { type: "paused" }
  | { type: "resumed" }
  | { type: "finished"; report: BatchReport };

// ---------------------------------------------------------------------------------------------
// Outputs (vertistage_outputs)

/** Wire names of `OutputKind`. */
export type OutputKind =
  | "syphon"
  | "spout2"
  | "v4l2loopback"
  | "shared-memory"
  | "virtual-camera"
  | "srt"
  | "udp-mpegts"
  | "rtmp";

export type SinkConfig =
  | { kind: "syphon"; name: string }
  | { kind: "spout2"; name: string }
  | { kind: "v4l2Loopback"; device: string }
  | { kind: "sharedMemory"; name: string }
  | { kind: "virtualCamera"; name: string }
  | { kind: "srt"; bind: string; port: number; latencyMs: number }
  | { kind: "udp"; host: string; port: number }
  | { kind: "rtmp"; url: string };

export interface SourceSetup {
  scene: string;
  input: string;
  created: boolean;
}

export interface LiveInfo {
  running: boolean;
  source: SourceSpec | null;
  outputs: SinkConfig[];
  recording: string | null;
}

// ---------------------------------------------------------------------------------------------
// App (apps/desktop/src-tauri)

export type UiMode = "simple" | "pro";
export type FfmpegSource = "bundled" | "system";

export interface ObsSettings {
  host: string;
  port: number;
}

export interface AppSettings {
  uiMode: UiMode;
  outputs: SinkConfig[];
  obs: ObsSettings;
  closeToTray: boolean;
  notifications: boolean;
  recordingsDir: string | null;
  lastProfile: string | null;
  keepAwake: boolean;
  ffmpegSource: FfmpegSource;
  autoUpdateCheck: boolean;
}

export interface BuildInfo {
  version: string;
  gitSha: string;
  target: string;
  profile: string;
}

export interface AppInfo {
  productName: string;
  build: BuildInfo;
  os: string;
  arch: string;
  /** Intel build running on Apple Silicon through Rosetta 2. */
  translated: boolean;
  cpu: string;
  tauriVersion: string;
  webviewVersion: string | null;
  preferredOutput: OutputKind;
}

export interface InstalledModel {
  id: string;
  path: string;
  bytes: number;
}

/** A model the app can download in one click (`model_catalog`). */
export interface CatalogModel {
  id: string;
  description: string;
  license: string;
  bytes: number | null;
  installed: boolean;
}

export interface StatusReport {
  ffmpeg: string | null;
  ffmpegBundled: boolean;
  ytDlp: string | null;
  models: InstalledModel[];
  providers: { id: ExecutionProvider; label: string }[];
  outputs: { kind: OutputKind; label: string; supported: boolean }[];
  dataDir: string;
  modelsDir: string;
  interruptedBatchItems: number;
  updater: boolean;
}

export interface LicenseTexts {
  license: string;
  licensing: string;
  authors: string;
  thirdParty: string;
  projectUrl: string;
}

export type AppRemoval =
  | { kind: "bundle"; path: string }
  | { kind: "appImage"; path: string }
  | { kind: "uninstaller"; path: string }
  | { kind: "package"; name: string }
  | { kind: "manual"; hint: string }
  | { kind: "development" };

export interface UninstallPlan {
  items: { label: string; path: string }[];
  exportsDir: string | null;
  app: AppRemoval;
  obsConfigured: boolean;
}

export interface UninstallOptions {
  deleteExports: boolean;
  removeObsSource: boolean;
}

export interface UpdateInfo {
  configured: boolean;
  available: string | null;
  notes: string | null;
}
