<script lang="ts">
  import { studio } from "../lib/studio.svelte";
  import type { Preset } from "../lib/types";
  import Icon from "./Icon.svelte";

  let applied = $state<Preset | null>(null);

  async function apply(id: Preset): Promise<void> {
    await studio.applyPreset(id);
    applied = id;
    setTimeout(() => {
      if (applied === id) applied = null;
    }, 1600);
  }
</script>

<div class="space-y-2 border-t border-studio-700 p-4">
  <span class="field-label">Event preset</span>
  <div class="grid grid-cols-1 gap-1.5">
    {#each studio.presets as preset (preset.id)}
      <button
        type="button"
        class="group flex items-start gap-2 rounded-lg border border-studio-700 px-3 py-2 text-left hover:border-studio-500 hover:bg-studio-800"
        onclick={() => apply(preset.id)}
      >
        <span class="min-w-0 flex-1">
          <span class="block text-sm font-medium text-studio-100">{preset.label}</span>
          <span class="block text-xs text-studio-400">{preset.description}</span>
        </span>
        {#if applied === preset.id}
          <Icon name="check" size={16} class="mt-0.5 text-frame-green" />
        {/if}
      </button>
    {/each}
  </div>
</div>
