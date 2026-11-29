<script lang="ts">
  import { revealPath } from "../lib/api";
  import { baseName, formatEta, formatTimecode, percent } from "../lib/format";
  import { studio } from "../lib/studio.svelte";
  import type { BatchItem, ItemState } from "../lib/types";
  import Icon from "./Icon.svelte";

  const items = $derived(studio.queue?.items ?? []);
  const done = $derived(items.filter((i) => i.state.state === "completed").length);
  const failed = $derived(items.filter((i) => i.state.state === "failed").length);
  const interrupted = $derived(items.filter((i) => i.state.state === "interrupted").length);
  const pending = $derived(items.filter((i) => i.state.state === "pending").length);
  const active = $derived(items.find((i) => isActive(i.state)) ?? null);
  const overall = $derived.by(() => {
    if (items.length === 0) return 0;
    const finished = items.filter((i) => isFinished(i.state)).length;
    const partial = active ? progressOf(active.state) / 100 : 0;
    return ((finished + partial) / items.length) * 100;
  });

  function isActive(state: ItemState): boolean {
    return (
      state.state === "probing" || state.state === "downloading" || state.state === "processing"
    );
  }

  function isFinished(state: ItemState): boolean {
    return state.state === "completed" || state.state === "failed" || state.state === "cancelled";
  }

  function progressOf(state: ItemState): number {
    if (state.state === "downloading" || state.state === "processing") return state.progressPct;
    if (state.state === "completed") return 100;
    return 0;
  }

  function label(item: BatchItem): string {
    if (item.title) return item.title;
    return item.source.type === "file" ? baseName(item.source.path) : item.source.url;
  }

  function stateText(state: ItemState): string {
    switch (state.state) {
      case "pending":
        return "Waiting";
      case "probing":
        return "Checking…";
      case "downloading":
        return `Downloading ${percent(state.progressPct)}`;
      case "processing":
        return `Reframing ${percent(state.progressPct)}${state.etaSec ? ` · ${formatEta(state.etaSec)}` : ""}`;
      case "completed":
        return `Done · ${formatTimecode(state.durationSec)}`;
      case "failed":
        return `Failed: ${state.reason}`;
      case "cancelled":
        return "Cancelled";
      case "interrupted":
        return "Interrupted";
    }
  }

  function tone(state: ItemState): string {
    switch (state.state) {
      case "completed":
        return "text-frame-green";
      case "failed":
        return "text-zone-red";
      case "interrupted":
      case "cancelled":
        return "text-led-amber";
      default:
        return isActive(state) ? "text-led-blue" : "text-studio-400";
    }
  }
</script>

<section class="shrink-0 border-t border-studio-700 bg-studio-850" aria-label="Batch queue">
  <div class="flex h-10 items-center gap-3 px-3">
    <button
      type="button"
      class="flex items-center gap-2 text-xs font-semibold tracking-wide text-studio-200 uppercase"
      aria-expanded={studio.drawerOpen}
      onclick={() => {
        studio.drawerOpen = !studio.drawerOpen;
        if (studio.drawerOpen) void studio.syncBatch();
      }}
    >
      <Icon name={studio.drawerOpen ? "chevronDown" : "chevronUp"} size={14} />
      <span
        class="led"
        class:led-blue={studio.batchRunning}
        class:led-blink={studio.batchRunning && studio.batchPaused}
      ></span>
      Batch Queue
    </button>
    <span class="font-mono text-[11px] text-studio-400">
      {#if items.length === 0}
        empty
      {:else}
        {done}/{items.length} done{failed ? ` · ${failed} failed` : ""}{pending
          ? ` · ${pending} waiting`
          : ""}
      {/if}
    </span>
    {#if studio.batchRunning}
      <div class="progress w-40"><div style:width="{overall}%"></div></div>
      {#if active}
        <span class="truncate text-xs text-studio-300">
          {label(active)} — {stateText(active.state)}
        </span>
      {/if}
    {/if}

    <div class="ml-auto flex items-center gap-1.5">
      {#if failed > 0 && !studio.batchRunning}
        <button type="button" class="btn px-2 py-1 text-xs" onclick={() => studio.retryFailed()}>
          <Icon name="refresh" size={13} /> Retry failed
        </button>
      {/if}
      {#if studio.batchRunning}
        {#if studio.batchPaused}
          <button
            type="button"
            class="btn btn-primary px-2.5 py-1 text-xs"
            onclick={() => studio.resumeBatch()}
          >
            <Icon name="play" size={13} /> Resume
          </button>
        {:else}
          <button type="button" class="btn px-2.5 py-1 text-xs" onclick={() => studio.pauseBatch()}>
            <Icon name="pause" size={13} /> Pause
          </button>
        {/if}
      {:else}
        <button
          type="button"
          class="btn btn-primary px-2.5 py-1 text-xs"
          disabled={pending === 0 && interrupted === 0}
          onclick={async () => {
            if (interrupted > 0) await studio.resumeInterrupted();
            await studio.startBatch();
          }}
        >
          <Icon name="play" size={13} /> Start Queue
        </button>
      {/if}
    </div>
  </div>

  {#if studio.drawerOpen}
    <div class="h-56 overflow-y-auto border-t border-studio-700">
      {#if interrupted > 0 && !studio.batchRunning}
        <div
          class="flex items-center gap-3 border-b border-studio-700 bg-led-amber/10 px-4 py-2 text-xs"
        >
          <Icon name="alert" size={14} class="text-led-amber" />
          <span class="flex-1">
            {interrupted} item{interrupted === 1 ? " was" : "s were"} interrupted last time.
          </span>
          <button
            type="button"
            class="btn px-2 py-1 text-xs"
            onclick={() => studio.resumeInterrupted()}
          >
            Resume them
          </button>
        </div>
      {/if}
      {#if items.length === 0}
        <p class="hint p-6 text-center">
          Add videos or links from the Batch tab, or with “Add to Batch Queue” after trimming a
          clip.
        </p>
      {:else}
        <ol class="divide-y divide-studio-700/70">
          {#each items as item, index (item.id)}
            <li class="flex items-center gap-3 px-4 py-2">
              <span class="w-6 text-right font-mono text-[11px] text-studio-500">{index + 1}</span>
              <Icon
                name={item.source.type === "file" ? "file" : "link"}
                size={14}
                class="text-studio-400"
              />
              <div class="min-w-0 flex-1">
                <p class="truncate text-sm" title={label(item)}>{label(item)}</p>
                <p class="truncate text-[11px] {tone(item.state)}">
                  {stateText(item.state)}
                  {#if item.clip}
                    <span class="text-studio-500">
                      · clip {formatTimecode(item.clip.startSec)}–{item.clip.endSec !== null
                        ? formatTimecode(item.clip.endSec)
                        : "end"}
                    </span>
                  {/if}
                </p>
              </div>
              {#if isActive(item.state)}
                <div class="progress w-28"><div style:width="{progressOf(item.state)}%"></div></div>
                <button
                  type="button"
                  class="icon-btn"
                  aria-label="Cancel this item"
                  onclick={() => studio.cancelBatchItem(item.id)}
                >
                  <Icon name="stop" size={14} />
                </button>
              {:else}
                {#if item.state.state === "completed"}
                  {@const output = item.state.outputPath}
                  <button
                    type="button"
                    class="icon-btn"
                    aria-label="Show the exported file"
                    onclick={() => revealPath(output)}
                  >
                    <Icon name="folder" size={14} />
                  </button>
                {/if}
                <button
                  type="button"
                  class="icon-btn"
                  aria-label="Move up"
                  disabled={index === 0}
                  onclick={() => studio.moveInQueue(item.id, index - 1)}
                >
                  <Icon name="arrowUp" size={14} />
                </button>
                <button
                  type="button"
                  class="icon-btn"
                  aria-label="Move down"
                  disabled={index === items.length - 1}
                  onclick={() => studio.moveInQueue(item.id, index + 1)}
                >
                  <Icon name="arrowDown" size={14} />
                </button>
                <button
                  type="button"
                  class="icon-btn"
                  aria-label="Remove from the queue"
                  onclick={() => studio.removeFromQueue(item.id)}
                >
                  <Icon name="trash" size={14} />
                </button>
              {/if}
            </li>
          {/each}
        </ol>
      {/if}
    </div>
  {/if}
</section>
