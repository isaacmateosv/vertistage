<script lang="ts">
  import { OUTPUT_LABELS, sinkKind } from "../lib/api";
  import { studio } from "../lib/studio.svelte";

  const telemetry = $derived(studio.running ? (studio.live?.telemetry ?? null) : null);
  const capture = $derived(studio.running ? (studio.live?.capture ?? null) : null);
  const outputs = $derived(
    studio.liveInfo.outputs.map((o) => OUTPUT_LABELS[sinkKind(o)]).join(", "),
  );
</script>

<footer
  class="flex h-7 shrink-0 items-center gap-2 overflow-hidden border-t border-studio-700 bg-studio-950 px-3 font-mono text-[11px] whitespace-nowrap text-studio-400"
>
  {#if !studio.backend}
    <span class="led led-amber"></span>
    <span>Browser preview — the engine runs only inside the desktop app</span>
  {:else if studio.engineError}
    <span class="led led-red"></span>
    <span>Engine unavailable: {studio.engineError}</span>
  {:else if studio.info}
    <span class="led led-green"></span>
    <span class="text-studio-200">VertiStage {studio.info.build.version}</span>
    <span>·</span>
    <span title="FFmpeg">
      {studio.status?.ffmpeg ? `FFmpeg ${studio.status.ffmpeg}` : "FFmpeg missing"}
    </span>
    <span>·</span>
    <span title="Online link resolver">
      {studio.status?.ytDlp ? `yt-dlp ${studio.status.ytDlp}` : "resolver not installed"}
    </span>
    {#if capture}
      <span>·</span>
      <span class:text-led-amber={capture.state !== "live"}>
        {#if capture.state === "live"}
          {capture.width}×{capture.height} @ {capture.fps.toFixed(0)}
        {:else}
          {capture.state}
        {/if}
      </span>
    {/if}
    {#if telemetry}
      <span>·</span>
      <span>
        out {telemetry.outputFps.toFixed(0)} fps · AI {telemetry.analysisHz.toFixed(0)} Hz
      </span>
    {/if}
    {#if outputs}
      <span>·</span>
      <span class="text-zone-red">→ {outputs}</span>
    {/if}
    <span
      class="ml-auto"
      class:text-led-amber={studio.info.translated}
      title={studio.info.translated
        ? "This is the Intel build running through Rosetta. Install the Apple Silicon (aarch64) build for full speed and Neural Engine acceleration."
        : undefined}
    >
      {studio.info.os}/{studio.info.arch}{studio.info.translated ? " (Rosetta)" : ""}
    </span>
  {:else}
    <span class="led led-amber"></span>
    <span>Connecting to the engine…</span>
  {/if}
</footer>
