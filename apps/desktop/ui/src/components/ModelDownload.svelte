<script lang="ts">
  import { onDestroy, onMount } from "svelte";

  import { describeError, downloadModel, modelCatalog, onModelProgress } from "../lib/api";
  import { formatBytes } from "../lib/format";
  import { studio } from "../lib/studio.svelte";
  import type { CatalogModel } from "../lib/types";

  interface Props {
    /** Sidebar card offering only the profile's model while it is missing (first run). */
    compact?: boolean;
  }

  let { compact = false }: Props = $props();

  let catalog = $state<CatalogModel[]>([]);
  let downloading = $state<string | null>(null);
  let received = $state(0);
  let unlisten: (() => void) | undefined;

  const offered = $derived(
    compact
      ? catalog.filter((m) => m.id === studio.profile.detector.model && !m.installed)
      : catalog,
  );

  async function load(): Promise<void> {
    try {
      catalog = await modelCatalog();
    } catch {
      catalog = [];
    }
  }

  onMount(async () => {
    unlisten = await onModelProgress((id, bytes) => {
      if (id === downloading) received = bytes;
    });
    await load();
  });

  onDestroy(() => unlisten?.());

  function progress(model: CatalogModel): string {
    if (!model.bytes) return formatBytes(received);
    return `${Math.min(100, Math.round((received / model.bytes) * 100))} %`;
  }

  async function download(model: CatalogModel): Promise<void> {
    downloading = model.id;
    received = 0;
    try {
      await downloadModel(model.id);
      await studio.refreshStatus();
      await load();
      studio.updateProfile((p) => (p.detector.model = model.id));
      studio.toast("success", "AI tracking is on", `${model.id} is installed and selected`);
    } catch (err) {
      studio.toast("error", "Model not downloaded", describeError(err));
    } finally {
      downloading = null;
    }
  }
</script>

{#if offered.length > 0}
  <div class={compact ? "space-y-2 border-t border-studio-700 p-4" : "space-y-1.5"}>
    <span class="field-label">{compact ? "AI tracking" : "Download a model"}</span>
    {#each offered as model (model.id)}
      <div class="flex items-center gap-2 rounded-lg border border-studio-700 px-3 py-2">
        <div class="min-w-0 flex-1">
          <span class="block text-sm font-medium text-studio-100">
            {compact ? "Off until a model is installed" : model.id}
          </span>
          <span class="block text-xs text-studio-400">{model.description} {model.license}.</span>
        </div>
        {#if model.installed}
          <span class="text-xs text-studio-400">Installed</span>
        {:else if downloading === model.id}
          <span class="text-xs text-studio-100 tabular-nums" aria-live="polite">
            {progress(model)}
          </span>
        {:else}
          <button
            type="button"
            class="btn shrink-0"
            disabled={downloading !== null}
            title={model.bytes ? `Download ${formatBytes(model.bytes)}` : "Download"}
            onclick={() => download(model)}
          >
            Download
          </button>
        {/if}
      </div>
    {/each}
  </div>
{/if}
