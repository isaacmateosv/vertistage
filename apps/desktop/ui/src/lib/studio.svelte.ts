// The studio's shared state and actions (Svelte 5 runes). Components read fields directly and
// call methods; every backend call goes through `api.ts`.

import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open, save } from "@tauri-apps/plugin-dialog";

import * as api from "./api";
import { DEFAULT_PRESETS, DEFAULT_PROFILE, DEFAULT_SETTINGS } from "./defaults";
import { baseName, isUrl, isVideoPath, safeStem, VIDEO_EXTENSIONS } from "./format";
import { resolveGeometry, restingViewport, type ViewportGeometry } from "./geometry";
import type {
  AppInfo,
  AppSettings,
  BatchEvent,
  BatchSettings,
  CaptureDevice,
  ClipRange,
  ExportEvent,
  LiveInfo,
  LiveState,
  LockCommand,
  LockStatus,
  Preset,
  PresetInfo,
  ProbeResult,
  Profile,
  QueueDocument,
  RectF,
  SinkConfig,
  Size,
  SourceSpec,
  StatusReport,
  UiMode,
  UpdateInfo,
  ZonePreset,
} from "./types";

export type SourceTab = "camera" | "online" | "file" | "batch";
export type EditorTool = "zone" | "lock" | "color" | "home";

/** Capture formats offered for cameras (`auto` lets the device choose). */
export const CAMERA_MODES = [
  { id: "auto", label: "Auto (device default)" },
  { id: "720p30", label: "1280×720 · 30 fps", width: 1280, height: 720, fps: 30 },
  { id: "1080p30", label: "1920×1080 · 30 fps", width: 1920, height: 1080, fps: 30 },
  { id: "1080p60", label: "1920×1080 · 60 fps", width: 1920, height: 1080, fps: 60 },
  { id: "2160p30", label: "3840×2160 · 30 fps", width: 3840, height: 2160, fps: 30 },
] as const;
export type CameraMode = (typeof CAMERA_MODES)[number]["id"];

export interface StageImage {
  bitmap: ImageBitmap;
  width: number;
  height: number;
}

export interface ExportUi {
  stage: ExportEvent["stage"];
  percent: number | null;
  fps: number | null;
  etaSec: number | null;
  output: string | null;
  error: string | null;
}

export interface Toast {
  id: number;
  kind: "info" | "success" | "error";
  title: string;
  body?: string;
  action?: { label: string; run: () => void };
}

const PROFILE_PUSH_MS = 120;
const STILL_DEBOUNCE_MS = 250;
const VIDEO_FILTER = [{ name: "Video", extensions: VIDEO_EXTENSIONS }];
const PROFILE_FILTER = [{ name: "VertiStage profile", extensions: ["json"] }];
const NO_LIVE: LiveInfo = { running: false, source: null, outputs: [], recording: null };

class Studio {
  readonly backend = api.hasBackend();

  // Engine and app state
  info = $state<AppInfo | null>(null);
  status = $state<StatusReport | null>(null);
  settings = $state<AppSettings>(structuredClone(DEFAULT_SETTINGS));
  profile = $state<Profile>(structuredClone(DEFAULT_PROFILE));
  presets = $state<PresetInfo[]>(DEFAULT_PRESETS);
  devices = $state<CaptureDevice[]>([]);
  devicesLoading = $state(false);
  engineError = $state<string | null>(null);
  ready = $state(false);

  // Source selection
  tab = $state<SourceTab>("camera");
  cameraId = $state("");
  cameraMode = $state<CameraMode>("auto");
  onlineUrl = $state("");
  probe = $state<ProbeResult | null>(null);
  probing = $state(false);
  probeError = $state<string | null>(null);
  quality = $state<string | null>(null);
  filePath = $state("");
  clipIn = $state(0);
  clipOut = $state<number | null>(null);
  resolverProgress = $state<number | null>(null);

  // Stage images and live session
  still = $state.raw<StageImage | null>(null);
  stillLoading = $state(false);
  liveSource = $state.raw<StageImage | null>(null);
  liveOutput = $state.raw<StageImage | null>(null);
  live = $state.raw<LiveState | null>(null);
  liveInfo = $state<LiveInfo>(NO_LIVE);
  starting = $state(false);
  record = $state(false);
  tool = $state<EditorTool>("zone");
  obsPassword = $state("");
  obsNeedsPassword = $state(false);

  // Export, batch, updates
  exportUi = $state<ExportUi | null>(null);
  queue = $state<QueueDocument | null>(null);
  queueError = $state<string | null>(null);
  batchRunning = $state(false);
  batchPaused = $state(false);
  drawerOpen = $state(false);
  update = $state<UpdateInfo | null>(null);
  updateProgress = $state<number | null>(null);

  // Overlays
  aboutOpen = $state(false);
  licensesOpen = $state(false);
  uninstallOpen = $state(false);
  manualOpen = $state(false);
  settingsOpen = $state(false);
  sourceCollapsed = $state(false);
  toasts = $state<Toast[]>([]);

  // ------------------------------------------------------------------------------------------
  // Derived state

  mode: UiMode = $derived(this.settings.uiMode);
  running = $derived(this.liveInfo.running);
  outputsActive = $derived(this.liveInfo.outputs.length > 0 || this.liveInfo.recording !== null);
  lockStatus: LockStatus | null = $derived(
    this.running ? (this.live?.target?.status ?? this.live?.telemetry.lockStatus ?? null) : null,
  );

  /** Probe-reported size of the selected file or online video (rotation applied). */
  probedSize: Size | null = $derived.by(() => {
    const probe = this.probe;
    if (!probe) return null;
    if (probe.kind === "file") return { width: probe.info.width, height: probe.info.height };
    if (probe.kind === "stream" && probe.info) {
      return { width: probe.info.width, height: probe.info.height };
    }
    return null;
  });

  /** Source canvas in full-resolution pixels (live frame, probe, still, else 1080p). */
  frameSize: Size = $derived.by(() => {
    if (this.running && this.live && this.live.frameWidth > 0) {
      return { width: this.live.frameWidth, height: this.live.frameHeight };
    }
    if (this.probedSize && this.tab !== "camera") return this.probedSize;
    if (this.still) return { width: this.still.width, height: this.still.height };
    return { width: 1920, height: 1080 };
  });

  /** The Dual-Frame geometry for the current canvas, zone and aspect (`null`: zone too small). */
  geometry: ViewportGeometry | null = $derived(
    resolveGeometry(this.frameSize, this.profile.redZone, this.profile.aspect),
  );

  /** Green viewport in source pixels: the engine's while live, else the resting position. */
  viewport: RectF | null = $derived.by(() => {
    if (this.running && this.live?.viewport) return this.live.viewport;
    return this.geometry
      ? restingViewport(this.geometry, this.profile.subject.fallback.home)
      : null;
  });

  /** What the stage editor shows: live frames while running, else the grabbed still. */
  stageImage: StageImage | null = $derived(
    this.running && this.liveSource ? this.liveSource : this.tab === "camera" ? null : this.still,
  );

  /** Duration of the selected file / online VOD, if known. */
  duration: number | null = $derived.by(() => {
    const probe = this.probe;
    if (!probe) return null;
    if (probe.kind === "file") return probe.info.durationSec;
    if (probe.kind === "online") return probe.media.isLive ? null : probe.media.durationSec;
    return probe.info?.durationSec ?? null;
  });

  isLiveSource = $derived.by(() => {
    const probe = this.probe;
    if (this.tab === "camera") return true;
    if (!probe) return false;
    if (probe.kind === "online") return probe.media.isLive;
    if (probe.kind === "stream") return probe.live;
    return false;
  });

  clipRange: ClipRange | null = $derived(
    this.clipIn > 0 || this.clipOut !== null
      ? { startSec: this.clipIn, endSec: this.clipOut }
      : null,
  );

  /** File path or URL the export / batch commands take, for the current tab. */
  exportInput: string | null = $derived.by(() => {
    if (this.tab === "file" && this.filePath) return this.filePath;
    if (this.tab === "online" && this.probe && !this.isLiveSource) {
      return this.probe.kind === "file" ? this.probe.path : this.probe.url;
    }
    return null;
  });

  sourceSpec: SourceSpec | null = $derived.by(() => {
    switch (this.tab) {
      case "camera": {
        if (!this.cameraId) return null;
        const mode = CAMERA_MODES.find((m) => m.id === this.cameraMode);
        return mode && "width" in mode
          ? {
              kind: "camera",
              device: this.cameraId,
              width: mode.width,
              height: mode.height,
              fps: mode.fps,
            }
          : { kind: "camera", device: this.cameraId };
      }
      case "file":
        return this.filePath
          ? { kind: "file", path: this.filePath, clip: this.clipRange, looped: true }
          : null;
      case "online": {
        const probe = this.probe;
        if (!probe) return null;
        if (probe.kind === "online")
          return { kind: "online", url: probe.url, format: this.quality };
        if (probe.kind === "stream") return { kind: "stream", url: probe.url };
        return { kind: "file", path: probe.path, clip: this.clipRange, looped: true };
      }
      case "batch":
        return null;
    }
  });

  title: string = $derived.by(() => {
    const probe = this.probe;
    if (probe?.kind === "online") return probe.media.title;
    if (this.tab === "file" && this.filePath)
      return baseName(this.filePath).replace(/\.[^.]+$/, "");
    if (probe?.kind === "stream") return probe.url;
    return "VertiStage";
  });

  exporting = $derived(
    this.exportUi !== null &&
      (this.exportUi.stage === "download" || this.exportUi.stage === "export"),
  );

  // ------------------------------------------------------------------------------------------
  // Startup

  async init(): Promise<void> {
    if (!this.backend) {
      this.ready = true;
      return;
    }
    try {
      const [info, settings, profile, presets, liveInfo] = await Promise.all([
        api.getAppInfo(),
        api.getSettings(),
        api.getProfile(),
        api.listPresets(),
        api.liveInfo(),
      ]);
      this.info = info;
      this.settings = settings;
      this.profile = profile;
      this.presets = presets;
      this.liveInfo = liveInfo;
    } catch (err) {
      this.engineError = api.describeError(err);
      this.ready = true;
      return;
    }
    await this.listen();
    // Status fills the model and hardware lists; wait briefly so the first frame is complete.
    await Promise.race([this.refreshStatus(), new Promise((resolve) => setTimeout(resolve, 1500))]);
    this.ready = true;
    void this.refreshDevices();
    void this.syncBatch();
    if (this.settings.autoUpdateCheck) void this.checkForUpdates(false);
  }

  private async listen(): Promise<void> {
    await api.subscribePreview((image) => void this.onPreview(image));
    await Promise.all([
      api.onLiveState((state) => (this.live = state)),
      api.onExportEvent((event) => this.onExport(event)),
      api.onBatchEvent((event) => this.onBatch(event)),
      api.onResolverProgress((bytes) => (this.resolverProgress = bytes)),
      api.onUpdateProgress((received, total) => {
        this.updateProgress = total ? Math.min(100, (received / total) * 100) : null;
      }),
      api.onOpenManual(() => (this.manualOpen = true)),
      api.onCheckUpdates(() => void this.checkForUpdates(true)),
      api.onOpenUninstall(() => {
        this.settingsOpen = false;
        this.uninstallOpen = true;
      }),
      getCurrentWebview().onDragDropEvent((event) => {
        if (event.payload.type === "drop") void this.onDrop(event.payload.paths);
      }),
    ]);
  }

  async refreshStatus(): Promise<void> {
    try {
      this.status = await api.getStatus();
    } catch (err) {
      this.toastError("Could not read the engine status", err);
    }
  }

  async refreshDevices(): Promise<void> {
    if (!this.backend) return;
    this.devicesLoading = true;
    try {
      this.devices = await api.listDevices();
      if (!this.cameraId || !this.devices.some((d) => d.id === this.cameraId)) {
        this.cameraId = this.devices[0]?.id ?? "";
      }
    } catch (err) {
      this.toastError("Could not list cameras", err);
    } finally {
      this.devicesLoading = false;
    }
  }

  // ------------------------------------------------------------------------------------------
  // Toasts

  private toastId = 0;

  toast(kind: Toast["kind"], title: string, body?: string, action?: Toast["action"]): void {
    const id = ++this.toastId;
    this.toasts = [...this.toasts, { id, kind, title, body, action }];
    const ttl = kind === "error" ? 9000 : action ? 12000 : 5000;
    setTimeout(() => this.dismissToast(id), ttl);
  }

  toastError(title: string, err: unknown): void {
    this.toast("error", title, api.describeError(err));
  }

  dismissToast(id: number): void {
    this.toasts = this.toasts.filter((t) => t.id !== id);
  }

  // ------------------------------------------------------------------------------------------
  // Settings, mode and profile

  async saveSettings(patch: Partial<AppSettings>): Promise<void> {
    const next = { ...$state.snapshot(this.settings), ...patch };
    this.settings = next;
    if (!this.backend) return;
    try {
      this.settings = await api.saveSettings(next);
    } catch (err) {
      this.toastError("Settings not saved", err);
    }
  }

  setMode(mode: UiMode): void {
    void this.saveSettings({ uiMode: mode });
  }

  private pushTimer: ReturnType<typeof setTimeout> | null = null;
  private lastPush = 0;
  private editVersion = 0;

  /** Edits the working profile locally and pushes it to the engine (throttled). */
  updateProfile(mutate: (profile: Profile) => void): void {
    mutate(this.profile);
    this.editVersion++;
    if (!this.backend || this.pushTimer) return;
    const wait = Math.max(0, PROFILE_PUSH_MS - (Date.now() - this.lastPush));
    this.pushTimer = setTimeout(() => {
      this.pushTimer = null;
      void this.pushProfile();
    }, wait);
  }

  private async pushProfile(): Promise<void> {
    const version = this.editVersion;
    this.lastPush = Date.now();
    try {
      const canonical = await api.setProfile($state.snapshot(this.profile));
      // A newer local edit is in flight; its own response will reconcile.
      if (version === this.editVersion) this.profile = canonical;
    } catch (err) {
      this.toastError("Setting not applied", err);
      if (version === this.editVersion) {
        this.profile = await api.getProfile().catch(() => this.profile);
      }
    }
  }

  private async replaceProfile(request: Promise<Profile>, failure: string): Promise<void> {
    try {
      this.editVersion++;
      this.profile = await request;
    } catch (err) {
      this.toastError(failure, err);
    }
  }

  applyPreset(preset: Preset): Promise<void> {
    if (!this.backend) return Promise.resolve();
    return this.replaceProfile(api.applyPreset(preset), "Preset not applied");
  }

  applyZonePreset(preset: ZonePreset): Promise<void> {
    if (!this.backend) return Promise.resolve();
    return this.replaceProfile(api.applyZonePreset(preset), "Zone preset not applied");
  }

  async importProfile(): Promise<void> {
    const path = await open({ title: "Import VertiStage profile", filters: PROFILE_FILTER });
    if (typeof path !== "string") return;
    await this.replaceProfile(api.loadProfileFile(path), "Profile not imported");
    this.toast("success", "Profile imported", this.profile.name);
  }

  async exportProfile(): Promise<void> {
    const path = await save({
      title: "Export VertiStage profile",
      defaultPath: `${safeStem(this.profile.name, "profile")}.vertistage.json`,
      filters: PROFILE_FILTER,
    });
    if (!path) return;
    try {
      await api.saveProfileFile(path);
      this.toast("success", "Profile exported", baseName(path), {
        label: "Show",
        run: () => void api.revealPath(path),
      });
    } catch (err) {
      this.toastError("Profile not exported", err);
    }
  }

  async lock(command: LockCommand): Promise<void> {
    if (!this.backend) return;
    try {
      this.editVersion++;
      this.profile = await api.lockCommand(command);
    } catch (err) {
      this.toastError("Subject lock", err);
    }
  }

  // ------------------------------------------------------------------------------------------
  // Sources

  setTab(tab: SourceTab): void {
    this.tab = tab;
    this.tool = "zone";
    if (tab === "batch") {
      this.drawerOpen = true;
      void this.syncBatch();
    }
  }

  async chooseFile(): Promise<void> {
    const path = await open({ title: "Open a video", filters: VIDEO_FILTER });
    if (typeof path === "string") await this.loadFile(path);
  }

  async loadFile(path: string): Promise<void> {
    this.tab = "file";
    this.filePath = path;
    this.clipIn = 0;
    this.clipOut = null;
    this.probe = null;
    this.probeError = null;
    this.setStill(null);
    if (!this.backend) return;
    this.probing = true;
    try {
      this.probe = await api.probeInput(path);
      const duration = this.duration;
      await this.grabStill(duration ? Math.min(duration * 0.1, 30) : 0);
    } catch (err) {
      this.probeError = api.describeError(err);
    } finally {
      this.probing = false;
    }
  }

  async probeUrl(): Promise<void> {
    const url = this.onlineUrl.trim();
    if (!url) return;
    this.tab = "online";
    this.probe = null;
    this.probeError = null;
    this.quality = null;
    this.clipIn = 0;
    this.clipOut = null;
    this.setStill(null);
    if (!this.backend) return;
    this.probing = true;
    try {
      this.probe = await api.probeInput(url);
      if (!this.isLiveSource) {
        const duration = this.duration;
        await this.grabStill(duration ? Math.min(duration * 0.1, 30) : 0);
      }
    } catch (err) {
      this.probeError = api.describeError(err);
    } finally {
      this.probing = false;
    }
  }

  private stillTimer: ReturnType<typeof setTimeout> | null = null;

  /** Re-grabs the still (debounced), e.g. while moving the In point. */
  requestStill(timeSec: number): void {
    if (this.stillTimer) clearTimeout(this.stillTimer);
    this.stillTimer = setTimeout(() => void this.grabStill(timeSec), STILL_DEBOUNCE_MS);
  }

  async grabStill(timeSec: number): Promise<void> {
    const input = this.tab === "file" ? this.filePath : this.exportInput;
    if (!input || !this.backend) return;
    this.stillLoading = true;
    try {
      const image = await api.grabFrame(input, timeSec);
      if (image) {
        const bitmap = await createImageBitmap(image.jpeg);
        this.setStill({ bitmap, width: image.width, height: image.height });
      }
    } catch (err) {
      this.toastError("Could not load a frame", err);
    } finally {
      this.stillLoading = false;
    }
  }

  private setStill(image: StageImage | null): void {
    this.still?.bitmap.close();
    this.still = image;
  }

  async installResolver(): Promise<void> {
    this.resolverProgress = 0;
    try {
      const version = await api.installResolver();
      this.toast("success", "Online link resolver ready", `yt-dlp ${version}`);
      await this.refreshStatus();
    } catch (err) {
      this.toastError("Resolver not installed", err);
    } finally {
      this.resolverProgress = null;
    }
  }

  private async onDrop(paths: string[]): Promise<void> {
    const videos = paths.filter(isVideoPath);
    const profiles = paths.filter((p) => p.endsWith(".json"));
    if (profiles.length === 1 && videos.length === 0 && profiles[0]) {
      await this.replaceProfile(api.loadProfileFile(profiles[0]), "Profile not imported");
      this.toast("success", "Profile imported", this.profile.name);
      return;
    }
    if (videos.length === 0) return;
    if (videos.length === 1 && this.tab !== "batch" && !this.drawerOpen && videos[0]) {
      await this.loadFile(videos[0]);
      return;
    }
    await this.addToQueue(videos);
  }

  // ------------------------------------------------------------------------------------------
  // Live preview and output

  private decoding: Record<number, boolean> = {};

  private async onPreview(image: api.PreviewImage): Promise<void> {
    if (this.decoding[image.tag] || !this.running) return;
    this.decoding[image.tag] = true;
    try {
      const bitmap = await createImageBitmap(image.jpeg);
      const frame = { bitmap, width: image.width, height: image.height };
      if (image.tag === api.TAG_SOURCE) {
        this.liveSource?.bitmap.close();
        this.liveSource = frame;
      } else {
        this.liveOutput?.bitmap.close();
        this.liveOutput = frame;
      }
    } catch {
      // A truncated JPEG is simply skipped; the next frame follows within ~66 ms.
    } finally {
      this.decoding[image.tag] = false;
    }
  }

  private clearLiveImages(): void {
    this.liveSource?.bitmap.close();
    this.liveOutput?.bitmap.close();
    this.liveSource = null;
    this.liveOutput = null;
    this.live = null;
  }

  /** Starts the preview (no outputs) for the current source. */
  async startPreview(): Promise<void> {
    await this.start([], false);
  }

  /** Starts live output: attaches the configured outputs (and recorder) to the session. */
  async goLive(): Promise<void> {
    const outputs = $state.snapshot(this.settings.outputs) as SinkConfig[];
    if (outputs.length === 0 && !this.record) {
      this.toast("info", "No outputs selected", "Pick Syphon, Spout2, SRT… under Outputs first.");
      return;
    }
    if (this.running) {
      this.starting = true;
      try {
        this.liveInfo = await api.setOutputs(outputs, this.record);
      } catch (err) {
        this.toastError("Live output did not start", err);
      } finally {
        this.starting = false;
      }
      return;
    }
    await this.start(outputs, this.record);
  }

  private async start(outputs: SinkConfig[], record: boolean): Promise<void> {
    const source = this.sourceSpec;
    if (!source) {
      this.toast("info", "Pick a source first");
      return;
    }
    if (!this.backend) return;
    this.starting = true;
    this.clearLiveImages();
    try {
      await api.startLive($state.snapshot(source) as SourceSpec, outputs, record);
      this.liveInfo = await api.liveInfo();
    } catch (err) {
      this.toastError("Could not start", err);
      this.liveInfo = await api.liveInfo().catch(() => NO_LIVE);
    } finally {
      this.starting = false;
    }
  }

  /** Detaches outputs but keeps the preview running. */
  async stopOutput(): Promise<void> {
    if (!this.running) return;
    this.starting = true;
    try {
      this.liveInfo = await api.setOutputs([], false);
    } catch (err) {
      this.toastError("Could not stop the output", err);
    } finally {
      this.starting = false;
    }
  }

  async stopPreview(): Promise<void> {
    if (!this.backend) return;
    this.starting = true;
    try {
      await api.stopLive();
    } catch (err) {
      this.toastError("Could not stop", err);
    } finally {
      this.liveInfo = await api.liveInfo().catch(() => NO_LIVE);
      this.clearLiveImages();
      this.starting = false;
    }
  }

  async connectObs(): Promise<void> {
    if (!this.backend) return;
    try {
      const setup = await api.obsAddSource(this.obsPassword || null);
      this.obsNeedsPassword = false;
      this.toast(
        "success",
        setup.created ? "Added to OBS" : "Already in OBS",
        `“${setup.input}” in scene “${setup.scene}”`,
      );
    } catch (err) {
      const message = api.describeError(err);
      if (/auth|password/i.test(message)) this.obsNeedsPassword = true;
      this.toast("error", "OBS setup failed", message);
    }
  }

  async setOutputsConfig(outputs: SinkConfig[]): Promise<void> {
    await this.saveSettings({ outputs });
    if (this.running && this.liveInfo.outputs.length > 0) {
      // Re-attach so a running output picks up the new configuration.
      try {
        this.liveInfo = await api.setOutputs(outputs, this.liveInfo.recording !== null);
      } catch (err) {
        this.toastError("Outputs not updated", err);
      }
    }
  }

  // ------------------------------------------------------------------------------------------
  // Export

  async exportVideo(): Promise<void> {
    const input = this.exportInput;
    if (!input) {
      this.toast("info", "Pick a video file or an online video first");
      return;
    }
    const aspect = this.profile.aspect.replace(":", "x");
    const output = await save({
      title: "Export vertical video",
      defaultPath: `${safeStem(this.title)}_${aspect}.mp4`,
      filters: [{ name: "MP4 video", extensions: ["mp4"] }],
    });
    if (!output) return;
    this.exportUi = {
      stage: isUrl(input) ? "download" : "export",
      percent: null,
      fps: null,
      etaSec: null,
      output: null,
      error: null,
    };
    try {
      await api.startExport(input, $state.snapshot(this.clipRange), output, false);
    } catch (err) {
      this.exportUi = null;
      this.toastError("Export did not start", err);
    }
  }

  cancelExport(): void {
    void api.cancelExport();
  }

  private onExport(event: ExportEvent): void {
    const ui: ExportUi = this.exportUi ?? {
      stage: event.stage,
      percent: null,
      fps: null,
      etaSec: null,
      output: null,
      error: null,
    };
    switch (event.stage) {
      case "download":
        this.exportUi = { ...ui, stage: "download", percent: event.percent };
        break;
      case "export":
        this.exportUi = {
          ...ui,
          stage: "export",
          percent: event.progress.percent,
          fps: event.progress.fps,
          etaSec: event.progress.etaSec,
        };
        break;
      case "done":
        this.exportUi = { ...ui, stage: "done", percent: 100, output: event.output };
        this.toast("success", "Export finished", baseName(event.output), {
          label: "Show",
          run: () => void api.revealPath(event.output),
        });
        break;
      case "failed":
        this.exportUi = { ...ui, stage: "failed", error: event.error };
        this.toast("error", "Export failed", event.error);
        break;
      case "cancelled":
        this.exportUi = null;
        this.toast("info", "Export cancelled");
        break;
    }
  }

  // ------------------------------------------------------------------------------------------
  // Batch queue

  async syncBatch(): Promise<void> {
    if (!this.backend) return;
    try {
      const [queue, state] = await Promise.all([api.batchSnapshot(), api.batchState()]);
      this.queue = queue;
      this.batchRunning = state.running;
      this.batchPaused = state.paused;
      this.queueError = null;
    } catch (err) {
      this.queueError = api.describeError(err);
    }
  }

  private onBatch(event: BatchEvent): void {
    switch (event.type) {
      case "itemUpdated":
        if (this.queue) {
          const items = [...this.queue.items];
          const at = items.findIndex((i) => i.id === event.item.id);
          if (at >= 0) items[at] = event.item;
          else items.splice(event.index, 0, event.item);
          this.queue = { ...this.queue, items };
        }
        return;
      case "started":
        this.batchRunning = true;
        this.batchPaused = false;
        break;
      case "paused":
        this.batchPaused = true;
        break;
      case "resumed":
        this.batchPaused = false;
        break;
      case "finished":
        this.batchRunning = false;
        this.batchPaused = false;
        this.toast("success", "Batch queue finished", this.reportHeadline(event.report), {
          label: "Open folder",
          run: () => void api.revealPath(event.report.outputDir),
        });
        break;
    }
    void this.syncBatch();
  }

  private reportHeadline(report: { completed: number; failed: number; total: number }): string {
    const failed = report.failed > 0 ? `, ${report.failed} failed` : "";
    return `${report.completed} of ${report.total} clips done${failed}`;
  }

  /** Runs a queue command; `false` (after an error toast) when it failed. */
  private async queueCall(
    request: () => Promise<QueueDocument>,
    failure: string,
  ): Promise<boolean> {
    try {
      this.queue = await request();
      this.queueError = null;
      return true;
    } catch (err) {
      this.toastError(failure, err);
      return false;
    }
  }

  /** Adds the given inputs, or the current file / online clip. */
  async addToQueue(inputs?: string[]): Promise<void> {
    const list = inputs ?? (this.exportInput ? [this.exportInput] : []);
    if (list.length === 0) {
      this.toast("info", "Pick a video file or an online video first");
      return;
    }
    const clip = inputs ? null : $state.snapshot(this.clipRange);
    if (!(await this.queueCall(() => api.batchAdd(list, clip), "Not added to the queue"))) return;
    this.drawerOpen = true;
    this.toast(
      "success",
      list.length === 1 ? "Added to the batch queue" : `${list.length} videos added to the queue`,
    );
  }

  async addFilesToQueue(): Promise<void> {
    const picked = await open({ title: "Add videos", multiple: true, filters: VIDEO_FILTER });
    if (Array.isArray(picked) && picked.length > 0) await this.addToQueue(picked);
  }

  addListToQueue(text: string): Promise<boolean> {
    return this.queueCall(() => api.batchAddList(text), "Links not added");
  }

  removeFromQueue(id: string): Promise<boolean> {
    return this.queueCall(() => api.batchRemove(id), "Not removed");
  }

  moveInQueue(id: string, index: number): Promise<boolean> {
    return this.queueCall(() => api.batchMove(id, index), "Not moved");
  }

  updateBatchSettings(patch: Partial<BatchSettings>): Promise<boolean> {
    const current = this.queue?.settings;
    if (!current) return Promise.resolve(false);
    const settings = { ...$state.snapshot(current), ...patch };
    return this.queueCall(() => api.batchUpdateSettings(settings), "Batch settings not saved");
  }

  async chooseBatchFolder(): Promise<void> {
    const dir = await open({
      title: "Output folder for the batch",
      directory: true,
      defaultPath: this.queue?.outputDir,
    });
    if (typeof dir === "string") {
      await this.queueCall(() => api.batchSetOutputDir(dir), "Folder not set");
    }
  }

  useCurrentProfileForBatch(): Promise<boolean> {
    return this.queueCall(() => api.batchUseCurrentProfile(), "Profile not applied");
  }

  async startBatch(): Promise<void> {
    try {
      await api.batchStart();
      this.batchRunning = true;
    } catch (err) {
      this.toastError("Queue did not start", err);
    }
  }

  async pauseBatch(): Promise<void> {
    await api.batchPause().catch((err) => this.toastError("Not paused", err));
    this.batchPaused = true;
  }

  async resumeBatch(): Promise<void> {
    await api.batchResume().catch((err) => this.toastError("Not resumed", err));
    this.batchPaused = false;
  }

  async cancelBatchItem(id: string): Promise<void> {
    await api.batchCancelItem(id).catch((err) => this.toastError("Not cancelled", err));
  }

  retryFailed(): Promise<boolean> {
    return this.queueCall(() => api.batchRetryFailed(), "Retry failed");
  }

  resumeInterrupted(): Promise<boolean> {
    return this.queueCall(() => api.batchResumeInterrupted(), "Resume failed");
  }

  // ------------------------------------------------------------------------------------------
  // Updates

  async checkForUpdates(manual: boolean): Promise<void> {
    if (!this.backend) return;
    try {
      this.update = await api.checkUpdates();
      if (!this.update.configured) {
        if (manual) this.toast("info", "Updates are not configured for this build");
      } else if (this.update.available) {
        this.toast("info", `VertiStage ${this.update.available} is available`, undefined, {
          label: "Install",
          run: () => void this.installUpdate(),
        });
      } else if (manual) {
        this.toast("success", "VertiStage is up to date");
      }
    } catch (err) {
      if (manual) this.toastError("Update check failed", err);
    }
  }

  async installUpdate(): Promise<void> {
    this.updateProgress = 0;
    try {
      await api.installUpdate();
    } catch (err) {
      this.toastError("Update not installed", err);
    } finally {
      this.updateProgress = null;
    }
  }
}

export const studio = new Studio();
