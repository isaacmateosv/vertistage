<script lang="ts">
  import logoUrl from "../../../../../assets/icon.svg";
  import { studio } from "../lib/studio.svelte";
  import Icon from "./Icon.svelte";

  const tracking = $derived.by(() => {
    switch (studio.lockStatus) {
      case "locked":
        return { led: "led-green", text: "Tracking" };
      case "searching":
        return { led: "led-amber", text: "Searching" };
      case "fallback":
        return { led: "led-amber", text: "Fallback" };
      case "idle":
        return { led: "", text: "No subject" };
      default:
        return { led: "", text: studio.running ? "Starting" : "Idle" };
    }
  });
</script>

<header class="flex h-12 shrink-0 items-center gap-3 border-b border-studio-700 bg-studio-850 px-3">
  <button
    type="button"
    class="icon-btn"
    aria-label={studio.sourceCollapsed ? "Show the source panel" : "Hide the source panel"}
    aria-pressed={!studio.sourceCollapsed}
    onclick={() => (studio.sourceCollapsed = !studio.sourceCollapsed)}
  >
    <Icon name="sidebar" />
  </button>
  <img src={logoUrl} alt="" class="size-7" draggable="false" />
  <span class="text-sm font-semibold tracking-wide">VertiStage</span>

  <div class="seg ml-2" role="group" aria-label="Interface mode">
    <button
      type="button"
      aria-pressed={studio.mode === "simple"}
      title="Operator mode: the essentials"
      onclick={() => studio.setMode("simple")}
    >
      Simple
    </button>
    <button
      type="button"
      aria-pressed={studio.mode === "pro"}
      title="Engineer mode: every parameter and live telemetry"
      onclick={() => studio.setMode("pro")}
    >
      Pro
    </button>
  </div>

  <div class="ml-auto flex items-center gap-4 text-xs text-studio-300">
    <span class="flex items-center gap-1.5" title="Subject tracking">
      <span class="led {tracking.led}"></span>{tracking.text}
    </span>
    <span class="flex items-center gap-1.5" title="Live output">
      <span class="led" class:led-red={studio.outputsActive}></span>
      {studio.outputsActive ? "On Air" : studio.running ? "Preview" : "Off Air"}
    </span>
    <span class="flex items-center gap-1.5" title="Batch queue">
      <span
        class="led"
        class:led-blue={studio.batchRunning}
        class:led-blink={studio.batchRunning && studio.batchPaused}
      ></span>
      {studio.batchRunning ? (studio.batchPaused ? "Batch paused" : "Batch running") : "Batch idle"}
    </span>
  </div>

  <div class="flex items-center gap-0.5 border-l border-studio-700 pl-2">
    <button
      type="button"
      class="icon-btn"
      aria-label="Settings"
      title="Settings"
      onclick={() => (studio.settingsOpen = true)}
    >
      <Icon name="sliders" size={17} />
    </button>
    <button
      type="button"
      class="icon-btn"
      aria-label="User manual"
      title="User manual"
      onclick={() => (studio.manualOpen = true)}
    >
      <Icon name="help" size={17} />
    </button>
    <button
      type="button"
      class="icon-btn"
      aria-label="About VertiStage"
      title="About VertiStage"
      onclick={() => (studio.aboutOpen = true)}
    >
      <Icon name="info" size={17} />
    </button>
  </div>
</header>
