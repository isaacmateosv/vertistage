<script lang="ts">
  import { onMount, tick } from "svelte";

  import { hasBackend, uiReady } from "./lib/api";

  import AboutModal from "./components/AboutModal.svelte";
  import BatchDrawer from "./components/BatchDrawer.svelte";
  import Header from "./components/Header.svelte";
  import ManualModal from "./components/ManualModal.svelte";
  import ModelDownload from "./components/ModelDownload.svelte";
  import OutputControls from "./components/OutputControls.svelte";
  import OutputPreview from "./components/OutputPreview.svelte";
  import PresetPicker from "./components/PresetPicker.svelte";
  import LicensesModal from "./components/LicensesModal.svelte";
  import Inspector from "./components/pro/Inspector.svelte";
  import SettingsModal from "./components/SettingsModal.svelte";
  import SourcePanel from "./components/source/SourcePanel.svelte";
  import StageEditor from "./components/StageEditor.svelte";
  import StatusBar from "./components/StatusBar.svelte";
  import Toasts from "./components/Toasts.svelte";
  import UninstallModal from "./components/UninstallModal.svelte";
  import { studio } from "./lib/studio.svelte";

  onMount(() => {
    void (async () => {
      await studio.init();
      await tick();
      // Two frames: the real layout has been laid out and painted before the window appears.
      requestAnimationFrame(() =>
        requestAnimationFrame(() => {
          if (hasBackend()) void uiReady().catch(() => undefined);
        }),
      );
    })();
  });

  const pro = $derived(studio.mode === "pro");
</script>

<div class="flex h-full flex-col">
  <Header />

  {#if studio.engineError}
    <div
      class="border-b border-zone-red/50 bg-zone-red/10 px-4 py-2 text-sm text-studio-100"
      role="alert"
    >
      The VertiStage engine could not start: {studio.engineError}
    </div>
  {/if}

  {#if studio.info?.translated}
    <div
      class="border-b border-led-amber/50 bg-led-amber/10 px-4 py-2 text-sm text-studio-100"
      role="status"
    >
      This is the Intel version of VertiStage running through Rosetta, which is slower and skips the
      Apple Neural Engine. Download <b>VertiStage_…_aarch64.dmg</b> from the releases page and replace
      this copy.
    </div>
  {/if}

  <div class="flex min-h-0 flex-1">
    {#if !studio.sourceCollapsed}
      <aside
        class="flex w-[300px] shrink-0 flex-col overflow-y-auto border-r border-studio-700 bg-studio-900 *:shrink-0"
      >
        <SourcePanel />
        <PresetPicker />
        <ModelDownload compact />
      </aside>
    {/if}

    <main class="flex min-w-0 flex-1 flex-col">
      <StageEditor />
    </main>

    <aside
      class="flex shrink-0 flex-col border-l border-studio-700 bg-studio-900"
      class:w-[300px]={!pro}
      class:w-[270px]={pro}
    >
      <OutputPreview />
      <OutputControls />
    </aside>

    {#if pro}
      <aside class="w-[330px] shrink-0 overflow-y-auto border-l border-studio-700 bg-studio-900">
        <Inspector />
      </aside>
    {/if}
  </div>

  <BatchDrawer />
  <StatusBar />
</div>

<Toasts />
<AboutModal />
<LicensesModal />
<ManualModal />
<SettingsModal />
<UninstallModal />
