<script lang="ts">
  import { describeError, uninstall, uninstallPlan } from "../lib/api";
  import { studio } from "../lib/studio.svelte";
  import type { UninstallPlan } from "../lib/types";
  import Icon from "./Icon.svelte";
  import Modal from "./ui/Modal.svelte";

  let plan = $state<UninstallPlan | null>(null);
  let error = $state<string | null>(null);
  let deleteExports = $state(false);
  let removeObsSource = $state(true);
  let confirmed = $state(false);
  let running = $state(false);

  $effect(() => {
    if (!studio.uninstallOpen || !studio.backend) return;
    confirmed = false;
    deleteExports = false;
    error = null;
    uninstallPlan()
      .then((p) => {
        plan = p;
        removeObsSource = p.obsConfigured;
      })
      .catch((err: unknown) => (error = describeError(err)));
  });

  const appLine = $derived.by(() => {
    switch (plan?.app.kind) {
      case "bundle":
        return `The VertiStage app (${plan.app.path})`;
      case "appImage":
        return `The VertiStage AppImage (${plan.app.path})`;
      case "uninstaller":
        return "The program files, shortcuts and registry entries (Windows uninstaller)";
      case "package":
        return `The ${plan.app.name} package (asks for your administrator password)`;
      case "manual":
        return plan.app.hint;
      case "development":
        return "Development build: the program files stay in place";
      default:
        return "";
    }
  });

  async function start(): Promise<void> {
    running = true;
    error = null;
    try {
      await uninstall({ deleteExports, removeObsSource });
      // The window closes once the data folders are released; a final summary follows.
    } catch (err) {
      running = false;
      error = describeError(err);
    }
  }
</script>

<Modal
  open={studio.uninstallOpen}
  title="Uninstall VertiStage"
  onclose={() => {
    if (!running) studio.uninstallOpen = false;
  }}
>
  <div class="space-y-4 p-5">
    {#if !studio.backend}
      <p class="hint">Uninstalling is available in the desktop app.</p>
    {:else if running}
      <div class="flex items-center gap-3 py-6">
        <span class="led led-red led-blink"></span>
        <p class="text-sm">Uninstalling… VertiStage will close and show a summary.</p>
      </div>
    {:else if plan}
      <p class="text-sm text-studio-200">
        This removes VertiStage and everything it stored on this computer. Live output, exports and
        the batch queue are stopped first. <b>This cannot be undone.</b>
      </p>

      <div class="space-y-1.5">
        <h3 class="field-label">Will be deleted</h3>
        <ul class="space-y-1 text-xs">
          {#each plan.items as item (item.path)}
            <li class="flex flex-col rounded-md bg-studio-950 px-2.5 py-1.5">
              <span class="text-studio-200">{item.label}</span>
              <span class="font-mono break-all text-studio-500">{item.path}</span>
            </li>
          {/each}
          {#if studio.info?.os === "macos"}
            <li class="rounded-md bg-studio-950 px-2.5 py-1.5 text-studio-200">
              Camera and microphone permissions for VertiStage
            </li>
          {/if}
          <li class="rounded-md bg-studio-950 px-2.5 py-1.5 text-studio-200">{appLine}</li>
        </ul>
      </div>

      <div class="space-y-2">
        {#if plan.exportsDir}
          <label class="flex cursor-pointer items-start gap-2.5 text-xs">
            <input type="checkbox" class="mt-0.5 accent-zone-red" bind:checked={deleteExports} />
            <span>
              <span class="text-studio-100">Also delete my exported videos and recordings</span>
              <span class="block font-mono break-all text-studio-500">{plan.exportsDir}</span>
              <span class="block text-studio-400">
                Videos you saved anywhere else are never touched.
              </span>
            </span>
          </label>
        {/if}
        {#if plan.obsConfigured}
          <label class="flex cursor-pointer items-start gap-2.5 text-xs">
            <input type="checkbox" class="mt-0.5" bind:checked={removeObsSource} />
            <span class="text-studio-100">
              Remove the “VertiStage Live” source from OBS (if OBS is open)
            </span>
          </label>
        {/if}
      </div>

      <label
        class="flex cursor-pointer items-start gap-2.5 rounded-lg border border-zone-red/50 bg-zone-red/10 p-3 text-xs"
      >
        <input type="checkbox" class="mt-0.5 accent-zone-red" bind:checked={confirmed} />
        <span class="text-studio-100">
          I understand that VertiStage and its data will be permanently deleted.
        </span>
      </label>
    {:else if !error}
      <p class="hint">Checking what VertiStage stored on this computer…</p>
    {/if}

    {#if error}
      <p class="text-xs text-zone-red">{error}</p>
    {/if}
  </div>

  {#snippet footer()}
    <button
      type="button"
      class="btn"
      disabled={running}
      onclick={() => (studio.uninstallOpen = false)}
    >
      Cancel
    </button>
    <button
      type="button"
      class="btn btn-live"
      disabled={!confirmed || running || !plan}
      onclick={start}
    >
      <Icon name="trash" size={14} /> Uninstall VertiStage
    </button>
  {/snippet}
</Modal>
