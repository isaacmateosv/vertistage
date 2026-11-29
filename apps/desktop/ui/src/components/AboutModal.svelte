<script lang="ts">
  import logoUrl from "../../../../../assets/icon.svg";
  import { openLink, revealPath } from "../lib/api";
  import { formatBytes } from "../lib/format";
  import { studio } from "../lib/studio.svelte";
  import Icon from "./Icon.svelte";
  import Modal from "./ui/Modal.svelte";

  const PROJECT_URL = "https://github.com/isaacmateosv/vertistage";
  const info = $derived(studio.info);
  const status = $derived(studio.status);

  $effect(() => {
    if (studio.aboutOpen) void studio.refreshStatus();
  });

  const rows = $derived.by(() => {
    if (!info) return [];
    return [
      ["Version", `${info.build.version} (${info.build.gitSha})`],
      ["Build", `${info.build.target} · ${info.build.profile}`],
      ["System", `${info.os} ${info.arch}`],
      ["Processor", info.cpu],
      ["Tauri", info.tauriVersion],
      ["WebView", info.webviewVersion ?? "—"],
      [
        "FFmpeg",
        status?.ffmpeg
          ? `${status.ffmpeg}${status.ffmpegBundled ? " (bundled, LGPL)" : " (system)"}`
          : "not found",
      ],
      ["Online link resolver", status?.ytDlp ? `yt-dlp ${status.ytDlp}` : "not installed"],
      ["AI hardware", status?.providers.map((p) => p.label).join(", ") || "—"],
    ] as const;
  });
</script>

<Modal open={studio.aboutOpen} title="About VertiStage" onclose={() => (studio.aboutOpen = false)}>
  <div class="space-y-5 p-5">
    <div class="flex items-center gap-4">
      <img src={logoUrl} alt="" class="size-16" draggable="false" />
      <div>
        <h3 class="text-lg font-semibold">VertiStage</h3>
        <p class="text-sm text-studio-300">Real-time AI vertical reframing studio</p>
        <p class="mt-1 text-xs text-studio-400">
          Orchestrated by <span class="font-medium text-studio-200">isaacmateosv</span> · Copyright 2026
          VertiStage contributors
        </p>
      </div>
    </div>

    <div class="flex flex-wrap items-center gap-2 rounded-lg border border-studio-700 p-3">
      <p class="min-w-0 flex-1 text-xs text-studio-300">
        Free for non-commercial use under the
        <span class="text-studio-100">PolyForm Noncommercial 1.0.0</span> licence. Commercial use is not
        permitted.
      </p>
      <button
        type="button"
        class="btn px-2.5 py-1 text-xs"
        onclick={() => (studio.licensesOpen = true)}
      >
        <Icon name="file" size={13} /> Licences
      </button>
      <button
        type="button"
        class="btn px-2.5 py-1 text-xs"
        disabled={!studio.backend}
        onclick={() => openLink(PROJECT_URL)}
      >
        <Icon name="external" size={13} /> Project page
      </button>
    </div>

    <dl class="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5 text-xs">
      {#each rows as [key, value] (key)}
        <dt class="text-studio-400">{key}</dt>
        <dd class="font-mono break-all text-studio-100">{value}</dd>
      {/each}
    </dl>

    {#if status}
      <div class="space-y-1.5">
        <h4 class="field-label">AI models</h4>
        {#if status.models.length === 0}
          <p class="hint">
            No detection model installed: VertiStage frames the Red Zone without tracking. Import an
            ONNX model in Pro mode → AI Engine.
          </p>
        {:else}
          <ul class="space-y-1 text-xs">
            {#each status.models as model (model.id)}
              <li class="flex justify-between font-mono">
                <span>{model.id}</span><span class="text-studio-400">
                  {formatBytes(model.bytes)}
                </span>
              </li>
            {/each}
          </ul>
        {/if}
        <button
          type="button"
          class="btn px-2 py-1 text-xs"
          onclick={() => revealPath(status.dataDir)}
        >
          <Icon name="folder" size={13} /> Open data folder
        </button>
      </div>
    {/if}

    <div class="space-y-2 rounded-lg border border-studio-700 p-3">
      <div class="flex items-center gap-2">
        <span class="flex-1 text-sm">Updates</span>
        <button
          type="button"
          class="btn px-2.5 py-1 text-xs"
          disabled={studio.updateProgress !== null}
          onclick={() => studio.checkForUpdates(true)}
        >
          <Icon name="refresh" size={13} /> Check for Updates
        </button>
      </div>
      {#if studio.update?.available}
        <p class="text-xs text-studio-200">VertiStage {studio.update.available} is available.</p>
        {#if studio.update.notes}
          <p class="max-h-24 overflow-y-auto text-xs whitespace-pre-line text-studio-400">
            {studio.update.notes}
          </p>
        {/if}
        <button
          type="button"
          class="btn btn-primary w-full"
          disabled={studio.updateProgress !== null}
          onclick={() => studio.installUpdate()}
        >
          {studio.updateProgress !== null
            ? `Downloading… ${studio.updateProgress.toFixed(0)}%`
            : "Install and Restart"}
        </button>
      {:else if studio.update && !studio.update.configured}
        <p class="hint">This build was made without an update channel.</p>
      {/if}
    </div>

    <p class="hint">
      VertiStage runs a bundled LGPL build of FFmpeg as a separate program, links ONNX Runtime (MIT)
      and downloads yt-dlp (Unlicense) on request — see Licences for every notice. Detection models
      are not included; models you import keep their own licences (Ultralytics YOLO models are
      AGPL-3.0). Only reframe content you have the right to use.
    </p>
  </div>
</Modal>
