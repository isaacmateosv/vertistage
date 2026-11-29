<script lang="ts">
  import { formatTimecode, parseTimecode } from "../../lib/format";
  import { studio } from "../../lib/studio.svelte";

  interface Props {
    duration: number;
  }

  let { duration }: Props = $props();

  let track: HTMLDivElement | undefined = $state();
  let dragging: "in" | "out" | null = null;

  const outValue = $derived(studio.clipOut ?? duration);
  const inPct = $derived((studio.clipIn / duration) * 100);
  const outPct = $derived((outValue / duration) * 100);
  const length = $derived(Math.max(0, outValue - studio.clipIn));

  function setIn(value: number): void {
    const v = Math.min(Math.max(0, value), outValue - 0.5);
    studio.clipIn = Math.round(v * 10) / 10;
    studio.requestStill(studio.clipIn);
  }

  function setOut(value: number): void {
    const v = Math.max(Math.min(duration, value), studio.clipIn + 0.5);
    studio.clipOut = v >= duration - 0.05 ? null : Math.round(v * 10) / 10;
  }

  function timeAt(e: PointerEvent): number {
    const rect = track?.getBoundingClientRect();
    if (!rect || rect.width <= 0) return 0;
    return Math.min(1, Math.max(0, (e.clientX - rect.left) / rect.width)) * duration;
  }

  function onpointerdown(e: PointerEvent): void {
    const t = timeAt(e);
    dragging = Math.abs(t - studio.clipIn) <= Math.abs(t - outValue) ? "in" : "out";
    track?.setPointerCapture(e.pointerId);
    onpointermove(e);
  }

  function onpointermove(e: PointerEvent): void {
    if (!dragging) return;
    if (dragging === "in") setIn(timeAt(e));
    else setOut(timeAt(e));
  }

  function onpointerup(e: PointerEvent): void {
    dragging = null;
    if (track?.hasPointerCapture(e.pointerId)) track.releasePointerCapture(e.pointerId);
  }

  function onkeydown(e: KeyboardEvent, which: "in" | "out"): void {
    const step = e.shiftKey ? 10 : 1;
    const d = e.key === "ArrowRight" ? step : e.key === "ArrowLeft" ? -step : 0;
    if (d === 0) return;
    e.preventDefault();
    if (which === "in") setIn(studio.clipIn + d);
    else setOut(outValue + d);
  }

  function commitText(which: "in" | "out", text: string): void {
    const value = parseTimecode(text);
    if (value === null) return;
    if (which === "in") setIn(value);
    else setOut(value);
  }
</script>

<div class="space-y-2">
  <div class="flex items-center justify-between">
    <span class="field-label">Clip · In / Out</span>
    <span class="font-mono text-[11px] text-studio-300">
      {formatTimecode(length)} of {formatTimecode(duration)}
    </span>
  </div>

  <div
    bind:this={track}
    class="relative h-8 cursor-pointer touch-none rounded-md bg-studio-950"
    role="presentation"
    {onpointerdown}
    {onpointermove}
    {onpointerup}
    onpointercancel={onpointerup}
  >
    <div
      class="absolute inset-y-0 rounded-md bg-led-blue/25"
      style:left="{inPct}%"
      style:right="{100 - outPct}%"
    ></div>
    <button
      type="button"
      class="absolute inset-y-0 w-2 -translate-x-1/2 rounded-sm bg-led-blue"
      style:left="{inPct}%"
      role="slider"
      aria-label="In point"
      aria-valuemin={0}
      aria-valuemax={duration}
      aria-valuenow={studio.clipIn}
      aria-valuetext={formatTimecode(studio.clipIn)}
      onkeydown={(e) => onkeydown(e, "in")}
    ></button>
    <button
      type="button"
      class="absolute inset-y-0 w-2 -translate-x-1/2 rounded-sm bg-led-blue"
      style:left="{outPct}%"
      role="slider"
      aria-label="Out point"
      aria-valuemin={0}
      aria-valuemax={duration}
      aria-valuenow={outValue}
      aria-valuetext={formatTimecode(outValue)}
      onkeydown={(e) => onkeydown(e, "out")}
    ></button>
  </div>

  <div class="grid grid-cols-2 gap-2">
    <label class="space-y-1">
      <span class="text-xs text-studio-400">In</span>
      <input
        class="input font-mono"
        value={formatTimecode(studio.clipIn, true)}
        onchange={(e) => commitText("in", e.currentTarget.value)}
      />
    </label>
    <label class="space-y-1">
      <span class="text-xs text-studio-400">Out</span>
      <input
        class="input font-mono"
        value={formatTimecode(outValue, true)}
        onchange={(e) => commitText("out", e.currentTarget.value)}
      />
    </label>
  </div>
  {#if studio.clipRange}
    <button
      type="button"
      class="text-xs text-led-blue hover:underline"
      onclick={() => {
        studio.clipIn = 0;
        studio.clipOut = null;
      }}
    >
      Use the whole video
    </button>
  {/if}
</div>
