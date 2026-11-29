<script lang="ts">
  import { aspectValue, outputSize } from "../lib/geometry";
  import { studio } from "../lib/studio.svelte";

  let canvas: HTMLCanvasElement | undefined = $state();
  let boxW = $state(0);
  let boxH = $state(0);

  const ratio = $derived(aspectValue(studio.profile.aspect));
  /** The largest box of the output aspect that fits the available space. */
  const fit = $derived.by(() => {
    if (boxW <= 0 || boxH <= 0) return { w: 0, h: 0 };
    const h = Math.min(boxH, boxW / ratio);
    return { w: Math.floor(h * ratio), h: Math.floor(h) };
  });
  const out = $derived(outputSize(studio.profile.aspect, studio.profile.output.width));
  const showingLive = $derived(studio.running && studio.liveOutput !== null);

  $effect(() => {
    const ctx = canvas?.getContext("2d");
    if (!canvas || !ctx) return;
    const live = studio.running ? studio.liveOutput : null;
    try {
      if (live) {
        if (canvas.width !== live.width || canvas.height !== live.height) {
          canvas.width = live.width;
          canvas.height = live.height;
        }
        ctx.drawImage(live.bitmap, 0, 0);
        return;
      }
      // Not live: crop the still with the resting Green viewport.
      const image = studio.stageImage;
      const viewport = studio.viewport;
      const size = studio.frameSize;
      const width = 360;
      const height = Math.round(width / ratio);
      if (canvas.width !== width || canvas.height !== height) {
        canvas.width = width;
        canvas.height = height;
      }
      ctx.fillStyle = "#07080a";
      ctx.fillRect(0, 0, width, height);
      if (image && viewport && size.width > 0) {
        const sx = image.width / size.width;
        const sy = image.height / size.height;
        ctx.imageSmoothingQuality = "high";
        ctx.drawImage(
          image.bitmap,
          viewport.x * sx,
          viewport.y * sy,
          viewport.w * sx,
          viewport.h * sy,
          0,
          0,
          width,
          height,
        );
      }
    } catch {
      // The bitmap was replaced before it was drawn; the next frame redraws.
    }
  });
</script>

<div class="flex min-h-0 flex-1 flex-col items-center gap-2 p-3">
  <div class="flex w-full items-center justify-between">
    <span class="field-label">Vertical output</span>
    <span class="chip">{out.width}×{out.height}</span>
  </div>
  <div
    class="flex min-h-0 w-full flex-1 items-center justify-center"
    bind:clientWidth={boxW}
    bind:clientHeight={boxH}
  >
    <div
      class="relative overflow-hidden rounded-xl border-2 bg-black shadow-xl shadow-black/50"
      class:border-zone-red={studio.outputsActive}
      class:border-frame-green={!studio.outputsActive}
      style:width="{fit.w}px"
      style:height="{fit.h}px"
    >
      <canvas bind:this={canvas} class="h-full w-full"></canvas>
      <div class="absolute top-2 left-2 flex gap-1">
        {#if studio.outputsActive}
          <span class="badge badge-live"><span class="led bg-white"></span> Live</span>
        {:else if showingLive}
          <span class="badge badge-muted">Preview</span>
        {:else if studio.stageImage}
          <span class="badge badge-muted">Framing</span>
        {/if}
        {#if studio.liveInfo.recording}
          <span class="badge badge-live">Rec</span>
        {/if}
      </div>
      {#if !studio.stageImage && !showingLive}
        <p
          class="absolute inset-0 flex items-center justify-center p-4 text-center text-xs text-studio-500"
        >
          The vertical shot appears here.
        </p>
      {/if}
    </div>
  </div>
</div>
