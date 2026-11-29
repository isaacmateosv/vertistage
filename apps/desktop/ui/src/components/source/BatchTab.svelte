<script lang="ts">
  import { studio } from "../../lib/studio.svelte";
  import Icon from "../Icon.svelte";
  import Toggle from "../ui/Toggle.svelte";

  let links = $state("");

  const queue = $derived(studio.queue);
  const usesCurrent = $derived(
    queue?.defaultProfile !== null && typeof queue?.defaultProfile === "object",
  );
</script>

<button type="button" class="btn btn-lg w-full" onclick={() => studio.addFilesToQueue()}>
  <Icon name="plus" /> Add Videos…
</button>
<p class="hint text-center">…or drop several video files on the window.</p>

<form
  class="space-y-2"
  onsubmit={async (e) => {
    e.preventDefault();
    if (await studio.addListToQueue(links)) links = "";
  }}
>
  <label class="field-label block" for="batch-links">Paste links (one per line)</label>
  <textarea
    id="batch-links"
    class="input h-28 resize-none font-mono text-[11px]"
    spellcheck="false"
    placeholder="https://youtube.com/watch?v=abc 00:10:00-00:11:00&#10;https://youtube.com/watch?v=abc 00:45:00 00:46:30&#10;https://vimeo.com/123456"
    bind:value={links}></textarea>
  <button type="submit" class="btn w-full" disabled={!links.trim()}>Add Links to Queue</button>
  <p class="hint">Optional times after a link keep only that part: start–end or start end.</p>
</form>

{#if queue}
  <div class="space-y-1">
    <span class="field-label">Save clips to</span>
    <button
      type="button"
      class="btn w-full justify-start text-left text-xs"
      title={queue.outputDir}
      onclick={() => studio.chooseBatchFolder()}
    >
      <Icon name="folder" size={14} />
      <span class="truncate">{queue.outputDir}</span>
    </button>
  </div>
  <button
    type="button"
    class="btn w-full text-xs"
    onclick={() => studio.useCurrentProfileForBatch()}
  >
    <Icon name="sliders" size={14} />
    {usesCurrent
      ? "Update queue with the current settings"
      : "Use the current settings for the queue"}
  </button>
  <Toggle
    label="Keep computer awake"
    hint="Prevents sleep while the queue runs overnight"
    checked={queue.settings.keepAwake}
    onchange={(v) => studio.updateBatchSettings({ keepAwake: v })}
  />
{:else if studio.queueError}
  <p class="text-xs text-zone-red">{studio.queueError}</p>
{/if}
