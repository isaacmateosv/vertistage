// Typed wrappers around the Tauri commands and events of `vertistage-desktop`.
// Command argument names are camelCase here; Tauri maps them to the Rust snake_case names.

import { Channel, invoke, isTauri } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import type {
  AppInfo,
  AppSettings,
  BatchEvent,
  BatchSettings,
  CaptureDevice,
  CatalogModel,
  ClipRange,
  ExportEvent,
  LicenseTexts,
  UninstallOptions,
  UninstallPlan,
  LiveInfo,
  LiveState,
  LockCommand,
  OutputKind,
  Preset,
  PresetInfo,
  ProbeResult,
  Profile,
  QueueDocument,
  SecretsStatus,
  SinkConfig,
  SourceSetup,
  SourceSpec,
  StatusReport,
  UpdateInfo,
  ZonePreset,
} from "./types";

/** True inside the Tauri webview; false in a plain browser (`pnpm dev` without the shell). */
export function hasBackend(): boolean {
  return isTauri();
}

/** Commands reject with a plain user-facing string; normalise anything else. */
export function describeError(err: unknown): string {
  if (typeof err === "string") return err;
  if (err instanceof Error) return err.message;
  return "unexpected error";
}

// ---------------------------------------------------------------------------------------------
// System

export const getAppInfo = () => invoke<AppInfo>("get_app_info");
export const getStatus = () => invoke<StatusReport>("get_status");
export const getSettings = () => invoke<AppSettings>("get_settings");
export const saveSettings = (settings: AppSettings) =>
  invoke<AppSettings>("save_settings", { settings });
export const listDevices = () => invoke<CaptureDevice[]>("list_devices");
export const readManual = () => invoke<string>("read_manual");
export const readLicenses = () => invoke<LicenseTexts>("read_licenses");
export const uninstallPlan = () => invoke<UninstallPlan>("uninstall_plan");
export const uninstall = (options: UninstallOptions) => invoke<void>("uninstall", { options });
export const installResolver = () => invoke<string>("install_resolver");
export const uiReady = () => invoke<void>("ui_ready");
export const importModel = (path: string) => invoke<string>("import_model", { path });
export const modelCatalog = () => invoke<CatalogModel[]>("model_catalog");
export const downloadModel = (id: string) => invoke<string>("download_model", { id });
export const revealPath = (path: string) => invoke<void>("reveal_path", { path });
export const openLink = (url: string) => invoke<void>("open_link", { url });
export const checkUpdates = () => invoke<UpdateInfo>("check_updates");
export const installUpdate = () => invoke<void>("install_update");

// ---------------------------------------------------------------------------------------------
// Profile and live sessions

export const getProfile = () => invoke<Profile>("get_profile");
export const setProfile = (profile: Profile) => invoke<Profile>("set_profile", { profile });
export const listPresets = () => invoke<PresetInfo[]>("list_presets");
export const applyPreset = (preset: Preset) => invoke<Profile>("apply_preset", { preset });
export const applyZonePreset = (preset: ZonePreset) =>
  invoke<Profile>("apply_zone_preset", { preset });
export const loadProfileFile = (path: string) => invoke<Profile>("load_profile_file", { path });
export const saveProfileFile = (path: string) => invoke<void>("save_profile_file", { path });
export const lockCommand = (command: LockCommand) => invoke<Profile>("lock_command", { command });

export const startLive = (source: SourceSpec, outputs: SinkConfig[], record: boolean) =>
  invoke<void>("start_live", { source, outputs, record });
export const setOutputs = (outputs: SinkConfig[], record: boolean) =>
  invoke<LiveInfo>("set_outputs", { outputs, record });
export const stopLive = () => invoke<void>("stop_live");
export const liveInfo = () => invoke<LiveInfo>("live_info");
export const obsAddSource = (password: string | null) =>
  invoke<SourceSetup>("obs_add_source", { password });

/** Preview message tags (first byte), see `preview.rs`. */
export const TAG_SOURCE = 1;
export const TAG_OUTPUT = 2;

export interface PreviewImage {
  tag: number;
  width: number;
  height: number;
  jpeg: Blob;
}

/** Decodes `[tag][u32 width][u32 height][JPEG…]` (little endian). */
export function decodePreview(buffer: ArrayBuffer): PreviewImage | null {
  if (buffer.byteLength < 12) return null;
  const view = new DataView(buffer);
  return {
    tag: view.getUint8(0),
    width: view.getUint32(1, true),
    height: view.getUint32(5, true),
    jpeg: new Blob([buffer.slice(9)], { type: "image/jpeg" }),
  };
}

/** Subscribes to live preview frames; the newest subscription replaces older ones. */
export async function subscribePreview(onFrame: (image: PreviewImage) => void): Promise<void> {
  const channel = new Channel<ArrayBuffer>((buffer) => {
    const image = decodePreview(buffer);
    if (image) onFrame(image);
  });
  await invoke("subscribe_preview", { channel });
}

// ---------------------------------------------------------------------------------------------
// Media

export const probeInput = (input: string) => invoke<ProbeResult>("probe_input", { input });
export async function grabFrame(input: string, timeSec: number): Promise<PreviewImage | null> {
  const buffer = await invoke<ArrayBuffer>("grab_frame", { input, timeSec });
  return decodePreview(buffer);
}
export const startExport = (
  input: string,
  clip: ClipRange | null,
  output: string,
  debugOverlay: boolean,
) => invoke<void>("start_export", { input, clip, output, debugOverlay });
export const cancelExport = () => invoke<void>("cancel_export");
export const sessionSecrets = () => invoke<SecretsStatus>("session_secrets");
export const setSessionSecrets = (cookiesFromBrowser: string | null, headers: [string, string][]) =>
  invoke<SecretsStatus>("set_session_secrets", { cookiesFromBrowser, headers });

// ---------------------------------------------------------------------------------------------
// Batch queue

export const batchSnapshot = () => invoke<QueueDocument>("batch_snapshot");
export const batchAdd = (inputs: string[], clip: ClipRange | null) =>
  invoke<QueueDocument>("batch_add", { inputs, clip });
export const batchAddList = (text: string) => invoke<QueueDocument>("batch_add_list", { text });
export const batchRemove = (id: string) => invoke<QueueDocument>("batch_remove", { id });
export const batchMove = (id: string, index: number) =>
  invoke<QueueDocument>("batch_move", { id, index });
export const batchUpdateSettings = (settings: BatchSettings) =>
  invoke<QueueDocument>("batch_update_settings", { settings });
export const batchSetOutputDir = (dir: string) =>
  invoke<QueueDocument>("batch_set_output_dir", { dir });
export const batchUseCurrentProfile = () => invoke<QueueDocument>("batch_use_current_profile");
export const batchStart = () => invoke<void>("batch_start");
export const batchPause = () => invoke<void>("batch_pause");
export const batchResume = () => invoke<void>("batch_resume");
export const batchCancelItem = (id: string) => invoke<void>("batch_cancel_item", { id });
export const batchRetryFailed = () => invoke<QueueDocument>("batch_retry_failed");
export const batchResumeInterrupted = () => invoke<QueueDocument>("batch_resume_interrupted");

// ---------------------------------------------------------------------------------------------
// Events

export const onLiveState = (cb: (state: LiveState) => void): Promise<UnlistenFn> =>
  listen<LiveState>("live://state", (e) => cb(e.payload));
export const onExportEvent = (cb: (event: ExportEvent) => void): Promise<UnlistenFn> =>
  listen<ExportEvent>("export://event", (e) => cb(e.payload));
export const onBatchEvent = (cb: (event: BatchEvent) => void): Promise<UnlistenFn> =>
  listen<BatchEvent>("batch://event", (e) => cb(e.payload));
export const onResolverProgress = (cb: (bytes: number) => void): Promise<UnlistenFn> =>
  listen<number>("resolver://progress", (e) => cb(e.payload));
export const onModelProgress = (cb: (id: string, bytes: number) => void): Promise<UnlistenFn> =>
  listen<[string, number]>("model://progress", (e) => cb(e.payload[0], e.payload[1]));
export const onUpdateProgress = (
  cb: (received: number, total: number | null) => void,
): Promise<UnlistenFn> =>
  listen<[number, number | null]>("update://progress", (e) => cb(e.payload[0], e.payload[1]));
export const onOpenManual = (cb: () => void): Promise<UnlistenFn> =>
  listen("app://open-manual", () => cb());
export const onCheckUpdates = (cb: () => void): Promise<UnlistenFn> =>
  listen("app://check-updates", () => cb());
export const onOpenUninstall = (cb: () => void): Promise<UnlistenFn> =>
  listen("app://open-uninstall", () => cb());

// ---------------------------------------------------------------------------------------------
// Output helpers

/** Display names, identical to `OutputKind::display_name` in Rust. */
export const OUTPUT_LABELS: Record<OutputKind, string> = {
  syphon: "Syphon",
  spout2: "Spout2",
  v4l2loopback: "v4l2loopback",
  "shared-memory": "OBS Plugin (shared memory)",
  "virtual-camera": "VertiStage Camera",
  srt: "Local SRT",
  "udp-mpegts": "MPEG-TS over UDP",
  rtmp: "RTMP",
};

/** The `OutputKind` of a configured sink. */
export function sinkKind(sink: SinkConfig): OutputKind {
  switch (sink.kind) {
    case "syphon":
      return "syphon";
    case "spout2":
      return "spout2";
    case "v4l2Loopback":
      return "v4l2loopback";
    case "sharedMemory":
      return "shared-memory";
    case "virtualCamera":
      return "virtual-camera";
    case "srt":
      return "srt";
    case "udp":
      return "udp-mpegts";
    case "rtmp":
      return "rtmp";
  }
}

/** A sink of `kind` with the same defaults as the Rust side. */
export function defaultSink(kind: OutputKind): SinkConfig {
  switch (kind) {
    case "syphon":
      return { kind: "syphon", name: "VertiStage Live" };
    case "spout2":
      return { kind: "spout2", name: "VertiStage Live" };
    case "v4l2loopback":
      return { kind: "v4l2Loopback", device: "/dev/video10" };
    case "shared-memory":
      return { kind: "sharedMemory", name: "vertistage-live" };
    case "virtual-camera":
      return { kind: "virtualCamera", name: "vertistage-live" };
    case "srt":
      return { kind: "srt", bind: "127.0.0.1", port: 9710, latencyMs: 20 };
    case "udp-mpegts":
      return { kind: "udp", host: "127.0.0.1", port: 9720 };
    case "rtmp":
      return { kind: "rtmp", url: "rtmp://127.0.0.1/live/vertistage" };
  }
}

/** Whether OBS can read this output directly (the 1-click setup needs one). */
export function obsReadable(sink: SinkConfig): boolean {
  return sink.kind !== "virtualCamera" && sink.kind !== "rtmp";
}

export const batchState = () => invoke<{ running: boolean; paused: boolean }>("batch_state");
