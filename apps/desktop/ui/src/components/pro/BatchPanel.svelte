<script lang="ts">
  import { studio } from "../../lib/studio.svelte";
  import Slider from "../ui/Slider.svelte";
  import Toggle from "../ui/Toggle.svelte";

  const settings = $derived(studio.queue?.settings ?? null);

  $effect(() => {
    if (!studio.queue && studio.backend) void studio.syncBatch();
  });
</script>

{#if settings}
  <Slider
    label="Parallel jobs"
    value={settings.maxWorkers}
    min={1}
    max={4}
    step={1}
    digits={0}
    hint="One at a time is best for laptops; more needs a strong GPU"
    onchange={(v) => studio.updateBatchSettings({ maxWorkers: v })}
  />
  <Toggle
    label="Download the next online video in the background"
    checked={settings.prefetch}
    onchange={(v) => studio.updateBatchSettings({ prefetch: v })}
  />
  <Slider
    label="Retries for failed items"
    value={settings.retries}
    min={0}
    max={10}
    step={1}
    digits={0}
    onchange={(v) => studio.updateBatchSettings({ retries: v })}
  />
  <Slider
    label="Wait before retrying"
    value={settings.backoffSec}
    min={5}
    max={600}
    step={5}
    digits={0}
    unit=" s"
    onchange={(v) => studio.updateBatchSettings({ backoffSec: v })}
  />
  <label class="block space-y-1">
    <span class="text-xs text-studio-300">File name template</span>
    <input
      class="input font-mono text-xs"
      value={settings.template}
      spellcheck="false"
      onchange={(e) => studio.updateBatchSettings({ template: e.currentTarget.value.trim() })}
    />
  </label>
  <p class="hint font-mono text-[10.5px]">
    {"{index:02} {title} {aspect} {profile} {source} {start} {end} {date} {id}"}
  </p>
  <Toggle
    label="Also write a debug-overlay video"
    hint="Shows the Red Zone, boxes and viewport for tuning"
    checked={settings.debugOverlay}
    onchange={(v) => studio.updateBatchSettings({ debugOverlay: v })}
  />
{:else}
  <p class="hint">{studio.queueError ?? "Loading the queue…"}</p>
{/if}
