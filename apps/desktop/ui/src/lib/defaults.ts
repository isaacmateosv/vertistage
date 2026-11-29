// Engine defaults mirrored for the browser preview (`pnpm dev` without the desktop shell).
// Inside the app the profile always comes from the engine.

import type { AppSettings, PresetInfo, Profile } from "./types";

export const DEFAULT_PROFILE: Profile = {
  name: "Default",
  description: "",
  redZone: { x: 0, y: 0, w: 1, h: 1 },
  aspect: "9:16",
  detector: {
    model: "yolox-nano",
    executionProvider: "auto",
    inputSize: 320,
    maxHz: 25,
    confidence: 0.35,
    nmsIou: 0.45,
    classes: [0],
    maxDetections: 50,
  },
  tracker: {
    highThreshold: 0.5,
    lowThreshold: 0.1,
    newTrackThreshold: 0.6,
    matchIou: 0.2,
    lowMatchIou: 0.5,
    tentativeMatchIou: 0.3,
    lostTimeoutMs: 1500,
    minBoxArea: 100,
  },
  subject: {
    autoStrategy: "balanced",
    colorLock: null,
    reidWindowMs: 5000,
    reidMinSimilarity: 0.6,
    switchMargin: 1.35,
    switchDwellMs: 600,
    fallback: { holdMs: 2000, action: "returnToCenter", home: null },
  },
  gimbal: {
    deadzone: 0.06,
    kp: 3.5,
    ki: 0,
    kd: 0,
    feedforward: 0.6,
    maxSpeed: 0.55,
    maxAccel: 1.6,
    headroom: 0.08,
    fallbackSpeed: 0.35,
  },
  sceneCut: { enabled: true, sensitivity: 0.5, cooldownMs: 500 },
  output: {
    width: 1080,
    fpsCap: null,
    scaleQuality: "balanced",
    encoder: "auto",
    bitrateKbps: 12000,
    audio: "passthrough",
    audioOffsetMs: 0,
  },
};

export const DEFAULT_SETTINGS: AppSettings = {
  uiMode: "simple",
  outputs: [{ kind: "syphon", name: "VertiStage Live" }],
  obs: { host: "127.0.0.1", port: 4455 },
  closeToTray: true,
  notifications: true,
  recordingsDir: null,
  lastProfile: null,
  keepAwake: true,
  ffmpegSource: "bundled",
  autoUpdateCheck: true,
};

export const DEFAULT_PRESETS: PresetInfo[] = [
  { id: "stageSpeaker", label: "Stage Speaker", description: "Calm, smooth follow for talks" },
  { id: "liveBand", label: "Live Band", description: "Faster pans for performers" },
  { id: "deskPodcast", label: "Desk / Podcast", description: "Seated, minimal motion" },
  { id: "fastAction", label: "Fast Action", description: "Sports and dance" },
  { id: "editedVideo", label: "Edited Video", description: "Snaps on scene cuts" },
];
