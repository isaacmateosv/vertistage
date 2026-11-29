<script lang="ts">
  import { studio, type SourceTab } from "../../lib/studio.svelte";
  import Icon, { type IconName } from "../Icon.svelte";
  import BatchTab from "./BatchTab.svelte";
  import CameraTab from "./CameraTab.svelte";
  import FileTab from "./FileTab.svelte";
  import OnlineTab from "./OnlineTab.svelte";

  const TABS: { id: SourceTab; label: string; icon: IconName }[] = [
    { id: "camera", label: "Camera", icon: "camera" },
    { id: "online", label: "Online Link", icon: "link" },
    { id: "file", label: "Local File", icon: "file" },
    { id: "batch", label: "Batch", icon: "list" },
  ];

  function onkeydown(e: KeyboardEvent): void {
    const index = TABS.findIndex((t) => t.id === studio.tab);
    const step = e.key === "ArrowRight" ? 1 : e.key === "ArrowLeft" ? -1 : 0;
    if (step === 0) return;
    e.preventDefault();
    const next = TABS[(index + step + TABS.length) % TABS.length];
    if (next) {
      studio.setTab(next.id);
      document.getElementById(`source-tab-${next.id}`)?.focus();
    }
  }
</script>

<div class="flex min-h-0 flex-col">
  <div
    class="flex border-b border-studio-700"
    role="tablist"
    aria-label="Source"
    tabindex="-1"
    {onkeydown}
  >
    {#each TABS as tab (tab.id)}
      <button
        id="source-tab-{tab.id}"
        type="button"
        role="tab"
        class="tab"
        aria-selected={studio.tab === tab.id}
        aria-controls="source-panel"
        tabindex={studio.tab === tab.id ? 0 : -1}
        disabled={studio.running && studio.tab !== tab.id && studio.outputsActive}
        title={studio.running && studio.outputsActive && studio.tab !== tab.id
          ? "Stop the live output before switching sources"
          : undefined}
        onclick={() => studio.setTab(tab.id)}
      >
        <Icon name={tab.icon} size={17} />
        {tab.label}
      </button>
    {/each}
  </div>
  <div id="source-panel" role="tabpanel" class="space-y-4 p-4">
    {#if studio.tab === "camera"}
      <CameraTab />
    {:else if studio.tab === "online"}
      <OnlineTab />
    {:else if studio.tab === "file"}
      <FileTab />
    {:else}
      <BatchTab />
    {/if}
  </div>
</div>
