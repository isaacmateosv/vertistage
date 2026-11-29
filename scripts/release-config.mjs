#!/usr/bin/env node
// Writes the Tauri config overrides for a release build to stdout (passed to
// `tauri build --config <file>`). Inputs come from the environment so CI can enable features
// only when their credentials exist:
//
//   TARGET            Rust target triple being built
//   REPOSITORY        owner/repo, for the updater endpoint
//   UPDATER_PUBKEY    minisign public key (repository variable TAURI_UPDATER_PUBKEY)
//   UPDATER_ENABLED   "true" when TAURI_SIGNING_PRIVATE_KEY is configured
//   APPLE_CERTIFICATE / APPLE_SIGNING_IDENTITY
//                     Developer ID signing; without them macOS bundles are ad-hoc signed
//
// Frameworks and the FFmpeg sidecars are bundled only if earlier CI steps produced them.

import { existsSync } from "node:fs";
import { join } from "node:path";

const env = process.env;
const target = env.TARGET ?? "";
const tauriDir = join(import.meta.dirname, "..", "apps", "desktop", "src-tauri");
const config = { bundle: {} };

if (target.endsWith("apple-darwin")) {
  const frameworks = ["Frameworks/Syphon.framework"];
  if (target.startsWith("x86_64")) frameworks.push("Frameworks/libonnxruntime.dylib");
  const present = frameworks.filter((f) => existsSync(join(tauriDir, f)));
  for (const missing of frameworks.filter((f) => !present.includes(f))) {
    console.error(`warning: ${missing} not found; the app will be built without it`);
  }
  if (present.length > 0) config.bundle.macOS = { frameworks: present };

  // No Developer ID certificate: ad-hoc sign the bundle so arm64 builds run and a downloaded
  // copy gets Gatekeeper's "Open Anyway" instead of "damaged". The hardened runtime is only
  // needed for notarization, and its library validation would reject the ad-hoc signed
  // frameworks (no Team ID), so it is left off for these builds.
  const identity = env.APPLE_SIGNING_IDENTITY ?? "";
  if (!env.APPLE_CERTIFICATE && (identity === "" || identity === "-")) {
    config.bundle.macOS = { ...config.bundle.macOS, signingIdentity: "-", hardenedRuntime: false };
  }
}

// LGPL FFmpeg from scripts/build-ffmpeg.sh: `binaries/vertistage-ffmpeg-<target>[.exe]`.
const exe = target.includes("windows") ? ".exe" : "";
const sidecars = ["vertistage-ffmpeg", "vertistage-ffprobe"];
if (target && sidecars.every((s) => existsSync(join(tauriDir, "binaries", `${s}-${target}${exe}`)))) {
  config.bundle.externalBin = sidecars.map((s) => `binaries/${s}`);
  config.bundle.resources = { "binaries/licenses/ffmpeg/": "licenses/ffmpeg/" };
} else if (target) {
  console.error(`warning: no bundled FFmpeg for ${target}; users will need a system FFmpeg`);
}

if (env.UPDATER_ENABLED === "true" && env.UPDATER_PUBKEY && env.REPOSITORY) {
  config.bundle.createUpdaterArtifacts = true;
  config.plugins = {
    updater: {
      pubkey: env.UPDATER_PUBKEY,
      endpoints: [`https://github.com/${env.REPOSITORY}/releases/latest/download/latest.json`],
    },
  };
} else if (env.UPDATER_ENABLED === "true") {
  console.error("warning: TAURI_UPDATER_PUBKEY is not set; building without the updater");
}

process.stdout.write(`${JSON.stringify(config, null, 2)}\n`);
