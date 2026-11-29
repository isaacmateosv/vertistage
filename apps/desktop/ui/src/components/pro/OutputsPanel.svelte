<script lang="ts">
  import { defaultSink, OUTPUT_LABELS, sinkKind } from "../../lib/api";
  import { studio } from "../../lib/studio.svelte";
  import type { OutputKind, SinkConfig } from "../../lib/types";
  import Icon from "../Icon.svelte";

  const outputs = $derived(studio.settings.outputs);
  const addable = $derived(
    (studio.status?.outputs ?? []).filter((o) => o.supported).map((o) => o.kind),
  );

  function replace(index: number, next: SinkConfig): void {
    const list = [...$state.snapshot(outputs)] as SinkConfig[];
    list[index] = next;
    void studio.setOutputsConfig(list);
  }

  function remove(index: number): void {
    void studio.setOutputsConfig(outputs.filter((_, i) => i !== index));
  }

  function add(kind: OutputKind): void {
    void studio.setOutputsConfig([
      ...($state.snapshot(outputs) as SinkConfig[]),
      defaultSink(kind),
    ]);
  }

  const port = (value: string, fallback: number) => {
    const n = Math.round(Number(value));
    return n >= 1 && n <= 65535 ? n : fallback;
  };
</script>

{#if outputs.length === 0}
  <p class="hint">No outputs: Start Live Output needs at least one (or Record).</p>
{/if}

{#each outputs as sink, index (index)}
  <div class="panel space-y-2 p-3">
    <div class="flex items-center gap-2">
      <span class="flex-1 text-xs font-semibold">{OUTPUT_LABELS[sinkKind(sink)]}</span>
      <button
        type="button"
        class="icon-btn"
        aria-label="Remove this output"
        onclick={() => remove(index)}
      >
        <Icon name="trash" size={13} />
      </button>
    </div>
    {#if sink.kind === "syphon" || sink.kind === "spout2" || sink.kind === "sharedMemory" || sink.kind === "virtualCamera"}
      <label class="block space-y-1">
        <span class="text-xs text-studio-400">
          {sink.kind === "syphon" || sink.kind === "spout2" ? "Sender name" : "Shared memory name"}
        </span>
        <input
          class="input font-mono"
          value={sink.name}
          spellcheck="false"
          onchange={(e) =>
            replace(index, { ...sink, name: e.currentTarget.value.trim() || sink.name })}
        />
      </label>
    {:else if sink.kind === "v4l2Loopback"}
      <label class="block space-y-1">
        <span class="text-xs text-studio-400">Device</span>
        <input
          class="input font-mono"
          value={sink.device}
          spellcheck="false"
          onchange={(e) =>
            replace(index, { ...sink, device: e.currentTarget.value.trim() || sink.device })}
        />
      </label>
    {:else if sink.kind === "srt"}
      <div class="grid grid-cols-[1fr_5rem] gap-2">
        <label class="space-y-1">
          <span class="text-xs text-studio-400">Listen on</span>
          <input
            class="input font-mono"
            value={sink.bind}
            spellcheck="false"
            onchange={(e) =>
              replace(index, { ...sink, bind: e.currentTarget.value.trim() || sink.bind })}
          />
        </label>
        <label class="space-y-1">
          <span class="text-xs text-studio-400">Port</span>
          <input
            class="input font-mono"
            type="number"
            value={sink.port}
            onchange={(e) =>
              replace(index, { ...sink, port: port(e.currentTarget.value, sink.port) })}
          />
        </label>
      </div>
      <label class="block space-y-1">
        <span class="text-xs text-studio-400">Latency (ms)</span>
        <input
          class="input font-mono"
          type="number"
          min="1"
          max="2000"
          value={sink.latencyMs}
          onchange={(e) =>
            replace(index, {
              ...sink,
              latencyMs: Math.min(
                2000,
                Math.max(1, Math.round(Number(e.currentTarget.value)) || 20),
              ),
            })}
        />
      </label>
      <p class="hint font-mono break-all">
        OBS Media Source: srt://{sink.bind === "0.0.0.0"
          ? "127.0.0.1"
          : sink.bind}:{sink.port}?mode=caller
      </p>
    {:else if sink.kind === "udp"}
      <div class="grid grid-cols-[1fr_5rem] gap-2">
        <label class="space-y-1">
          <span class="text-xs text-studio-400">Host</span>
          <input
            class="input font-mono"
            value={sink.host}
            spellcheck="false"
            onchange={(e) =>
              replace(index, { ...sink, host: e.currentTarget.value.trim() || sink.host })}
          />
        </label>
        <label class="space-y-1">
          <span class="text-xs text-studio-400">Port</span>
          <input
            class="input font-mono"
            type="number"
            value={sink.port}
            onchange={(e) =>
              replace(index, { ...sink, port: port(e.currentTarget.value, sink.port) })}
          />
        </label>
      </div>
    {:else if sink.kind === "rtmp"}
      <label class="block space-y-1">
        <span class="text-xs text-studio-400">RTMP URL (with stream key)</span>
        <input
          class="input font-mono"
          type="password"
          value={sink.url}
          spellcheck="false"
          autocomplete="off"
          onchange={(e) =>
            replace(index, { ...sink, url: e.currentTarget.value.trim() || sink.url })}
        />
      </label>
    {/if}
  </div>
{/each}

<div class="flex flex-wrap gap-1.5">
  {#each addable as kind (kind)}
    <button type="button" class="btn px-2 py-1 text-[11px]" onclick={() => add(kind)}>
      <Icon name="plus" size={12} />
      {OUTPUT_LABELS[kind]}
    </button>
  {/each}
</div>
