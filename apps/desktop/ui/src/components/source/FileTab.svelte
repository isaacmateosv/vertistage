<script lang="ts">
  import { baseName, formatTimecode } from "../../lib/format";
  import { studio } from "../../lib/studio.svelte";
  import Icon from "../Icon.svelte";
  import ClipTrimmer from "./ClipTrimmer.svelte";

  const info = $derived(studio.probe?.kind === "file" ? studio.probe.info : null);
</script>

<button
  type="button"
  class="btn btn-lg w-full"
  disabled={studio.running && studio.outputsActive}
  onclick={() => studio.chooseFile()}
>
  <Icon name="folder" /> Open Video…
</button>
<p class="hint text-center">…or drop a video file anywhere on the window.</p>

{#if studio.filePath}
  <div class="panel space-y-1 p-3">
    <p class="truncate text-sm font-medium" title={studio.filePath}>{baseName(studio.filePath)}</p>
    {#if studio.probing}
      <p class="hint">Reading the video…</p>
    {:else if info}
      <p class="font-mono text-[11px] text-studio-400">
        {info.width}×{info.height} · {info.fps.toFixed(2)} fps · {formatTimecode(info.durationSec)}
        · {info.videoCodec}{info.audioCodec ? ` + ${info.audioCodec}` : " · no audio"}
      </p>
    {/if}
    {#if studio.probeError}
      <p class="text-xs text-zone-red">{studio.probeError}</p>
    {/if}
  </div>
{/if}

{#if studio.duration}
  <ClipTrimmer duration={studio.duration} />
{/if}
