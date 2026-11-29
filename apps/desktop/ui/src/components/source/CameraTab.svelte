<script lang="ts">
  import { CAMERA_MODES, studio } from "../../lib/studio.svelte";
  import Icon from "../Icon.svelte";
  import Select from "../ui/Select.svelte";

  const modes = CAMERA_MODES.map((m) => ({ value: m.id, label: m.label }));
</script>

<div class="space-y-2">
  <div class="flex items-center justify-between">
    <span class="field-label">Cameras & capture devices</span>
    <button
      type="button"
      class="icon-btn"
      aria-label="Refresh the device list"
      title="Refresh after plugging in a camera"
      disabled={studio.devicesLoading}
      onclick={() => studio.refreshDevices()}
    >
      <Icon name="refresh" size={14} class={studio.devicesLoading ? "animate-spin" : ""} />
    </button>
  </div>

  {#if studio.devices.length === 0}
    <p class="hint rounded-lg border border-dashed border-studio-600 p-3">
      {studio.devicesLoading
        ? "Looking for cameras…"
        : "No camera found. Connect a webcam, a capture card or your phone, then refresh."}
    </p>
  {:else}
    <div class="space-y-1" role="radiogroup" aria-label="Camera">
      {#each studio.devices as device (device.id)}
        <label
          class="flex cursor-pointer items-center gap-2.5 rounded-lg border px-3 py-2 text-sm"
          class:border-led-blue={studio.cameraId === device.id}
          class:bg-studio-800={studio.cameraId === device.id}
          class:border-studio-700={studio.cameraId !== device.id}
        >
          <input
            type="radio"
            name="camera"
            class="accent-led-blue"
            value={device.id}
            checked={studio.cameraId === device.id}
            disabled={studio.running && studio.outputsActive}
            onchange={() => (studio.cameraId = device.id)}
          />
          <span class="min-w-0 flex-1 truncate">{device.name}</span>
          {#if studio.mode === "pro"}<span class="chip">{device.backend}</span>{/if}
        </label>
      {/each}
    </div>
  {/if}
</div>

{#if studio.mode === "pro"}
  <Select
    label="Capture format"
    value={studio.cameraMode}
    options={modes}
    hint="Ask the device for a specific resolution and frame rate"
    onchange={(v) => (studio.cameraMode = v)}
  />
{/if}

{#if studio.running && studio.tab === "camera"}
  <p class="hint">Changing the camera takes effect the next time you start the preview.</p>
{/if}

<details class="rounded-lg border border-studio-700 p-3 text-xs text-studio-300">
  <summary class="cursor-pointer font-semibold text-studio-200">Connecting a DSLR or phone</summary>
  <ul class="mt-2 list-disc space-y-1 pl-4">
    <li><b>Canon / Sony / Nikon:</b> install the maker's webcam utility, then pick it above.</li>
    <li><b>iPhone:</b> Continuity Camera appears automatically on macOS 13+.</li>
    <li><b>Android 14+:</b> plug in by USB and choose “Webcam” on the phone.</li>
    <li><b>Wi-Fi apps:</b> paste their RTSP or SRT address under Online Link.</li>
  </ul>
  <button
    type="button"
    class="mt-2 text-led-blue hover:underline"
    onclick={() => (studio.manualOpen = true)}
  >
    Open the camera guide
  </button>
</details>
