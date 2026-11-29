<script lang="ts">
  import { studio } from "../lib/studio.svelte";

  const t = $derived(studio.live?.telemetry ?? null);
  const target = $derived(studio.live?.target ?? null);

  type Row = { label: string; value: string; warn: boolean };

  const rows: Row[] = $derived.by(() => {
    if (!t) return [];
    return [
      { label: "Capture", value: `${t.captureFps.toFixed(1)} fps`, warn: t.captureFps < 20 },
      { label: "AI rate", value: `${t.analysisHz.toFixed(1)} Hz`, warn: t.analysisHz < 10 },
      { label: "Inference", value: `${t.inferenceMs.toFixed(1)} ms`, warn: t.inferenceMs > 40 },
      { label: "Analysis", value: `${t.analysisMs.toFixed(1)} ms`, warn: t.analysisMs > 50 },
      { label: "Render", value: `${t.renderMs.toFixed(2)} ms`, warn: t.renderMs > 12 },
      { label: "Output", value: `${t.outputFps.toFixed(1)} fps`, warn: t.outputFps < 50 },
      { label: "Frames out", value: String(t.framesOut), warn: false },
      { label: "Sink errors", value: String(t.sinkErrors), warn: t.sinkErrors > 0 },
      { label: "Reconnects", value: String(t.reconnects), warn: t.reconnects > 0 },
    ];
  });
</script>

{#if t}
  <div
    class="pointer-events-none absolute top-3 left-3 w-44 rounded-lg border border-studio-700 bg-studio-950/85 p-2.5 font-mono text-[10.5px] backdrop-blur"
    aria-label="Telemetry"
  >
    <div class="mb-1.5 flex items-center justify-between text-studio-400">
      <span class="font-sans text-[10px] font-semibold tracking-widest uppercase">Telemetry</span>
      {#if target?.sceneCut.cut}<span class="badge badge-muted">cut</span>{/if}
    </div>
    {#each rows as row (row.label)}
      <div class="flex justify-between tabular-nums">
        <span class="text-studio-400">{row.label}</span>
        <span class={row.warn ? "text-led-amber" : "text-studio-100"}>{row.value}</span>
      </div>
    {/each}
    {#if target}
      <div class="mt-1.5 flex justify-between border-t border-studio-700 pt-1.5 tabular-nums">
        <span class="text-studio-400">Target</span>
        <span class="text-studio-100">
          {target.targetId !== null ? `#${target.targetId}` : "—"}
          · {(target.confidence * 100).toFixed(0)}%
        </span>
      </div>
      {#if target.error}
        <p class="mt-1 font-sans text-[10px] text-zone-red">{target.error}</p>
      {/if}
    {/if}
  </div>
{/if}
