<script lang="ts">
  import { open } from "@tauri-apps/plugin-dialog";

  import { studio } from "../lib/studio.svelte";
  import Icon from "./Icon.svelte";
  import Modal from "./ui/Modal.svelte";
  import Toggle from "./ui/Toggle.svelte";

  const s = $derived(studio.settings);

  async function chooseRecordings(): Promise<void> {
    const dir = await open({ title: "Folder for live recordings", directory: true });
    if (typeof dir === "string") await studio.saveSettings({ recordingsDir: dir });
  }
</script>

<Modal open={studio.settingsOpen} title="Settings" onclose={() => (studio.settingsOpen = false)}>
  <div class="space-y-5 p-5">
    <section class="space-y-3">
      <h3 class="field-label">General</h3>
      <Toggle
        label="Keep running in the menu bar"
        hint="Closing the window during live output or a batch run keeps them going."
        checked={s.closeToTray}
        onchange={(v) => studio.saveSettings({ closeToTray: v })}
      />
      <Toggle
        label="Notifications"
        hint="Batch finished, export done, source disconnected, subject lost."
        checked={s.notifications}
        onchange={(v) => studio.saveSettings({ notifications: v })}
      />
      <Toggle
        label="Keep the computer awake during live output"
        checked={s.keepAwake}
        onchange={(v) => studio.saveSettings({ keepAwake: v })}
      />
      <Toggle
        label="Check for updates when VertiStage starts"
        hint="New releases also bring the newest FFmpeg."
        checked={s.autoUpdateCheck}
        onchange={(v) => studio.saveSettings({ autoUpdateCheck: v })}
      />
    </section>

    <section class="space-y-2">
      <h3 class="field-label">FFmpeg</h3>
      <Toggle
        label="Use the FFmpeg installed on this computer"
        hint="Instead of the bundled LGPL build — for example a newer version or one with x264. Applies to the next preview or export."
        checked={s.ffmpegSource === "system"}
        onchange={(v) => {
          void studio
            .saveSettings({ ffmpegSource: v ? "system" : "bundled" })
            .then(() => studio.refreshStatus());
        }}
      />
      {#if studio.status}
        <p class="hint font-mono">
          {studio.status.ffmpeg ?? "FFmpeg not found"}
          {studio.status.ffmpeg ? (studio.status.ffmpegBundled ? "· bundled" : "· system") : ""}
        </p>
      {/if}
    </section>

    <section class="space-y-2">
      <h3 class="field-label">Live recordings</h3>
      <div class="flex gap-2">
        <p class="input truncate text-xs" title={s.recordingsDir ?? ""}>
          {s.recordingsDir ?? "Videos/VertiStage (default)"}
        </p>
        <button type="button" class="btn shrink-0" onclick={chooseRecordings}>
          <Icon name="folder" size={14} /> Change…
        </button>
      </div>
      {#if s.recordingsDir}
        <button
          type="button"
          class="text-xs text-led-blue hover:underline"
          onclick={() => studio.saveSettings({ recordingsDir: null })}
        >
          Use the default folder
        </button>
      {/if}
    </section>

    <section class="space-y-2">
      <h3 class="field-label">OBS WebSocket</h3>
      <div class="grid grid-cols-[1fr_6rem] gap-2">
        <label class="space-y-1">
          <span class="text-xs text-studio-400">Host</span>
          <input
            class="input font-mono"
            value={s.obs.host}
            spellcheck="false"
            onchange={(e) =>
              studio.saveSettings({ obs: { ...s.obs, host: e.currentTarget.value.trim() } })}
          />
        </label>
        <label class="space-y-1">
          <span class="text-xs text-studio-400">Port</span>
          <input
            class="input font-mono"
            type="number"
            min="1"
            max="65535"
            value={s.obs.port}
            onchange={(e) =>
              studio.saveSettings({
                obs: { ...s.obs, port: Number(e.currentTarget.value) || 4455 },
              })}
          />
        </label>
      </div>
      <p class="hint">The password is asked for when needed and kept in memory only.</p>
    </section>

    <section class="space-y-2 rounded-lg border border-zone-red/40 p-3">
      <h3 class="field-label text-zone-red">Uninstall</h3>
      <p class="hint">
        Removes VertiStage and everything it stored on this computer — settings, profiles, models,
        caches, logs and permissions — then quits.
      </p>
      <button
        type="button"
        class="btn border-zone-red/60 text-zone-red"
        onclick={() => {
          studio.settingsOpen = false;
          studio.uninstallOpen = true;
        }}
      >
        <Icon name="trash" size={14} /> Uninstall VertiStage…
      </button>
    </section>
  </div>
</Modal>
