<script lang="ts">
  import { simulateStep } from "../../lib/gimbalSim";
  import { studio } from "../../lib/studio.svelte";

  const WIDTH = 280;
  const HEIGHT = 120;
  const SECONDS = 3;

  const canvasWidth = $derived(studio.frameSize.width);
  const cropWidth = $derived(studio.geometry?.crop.width ?? canvasWidth * 0.32);
  const step = $derived(
    simulateStep(studio.profile.gimbal, {
      canvasWidth,
      cropWidth,
      stepFraction: 0.25,
      seconds: SECONDS,
    }),
  );
  const walk = $derived(
    simulateStep(studio.profile.gimbal, {
      canvasWidth,
      cropWidth,
      stepFraction: 0.05,
      walkSpeed: 0.08,
      seconds: SECONDS,
    }),
  );

  const maxY = $derived(
    Math.max(1.2, ...step.samples.map((s) => s.pos), ...walk.samples.map((s) => s.target / 5)),
  );
  const x = (t: number) => (t / SECONDS) * WIDTH;
  const y = (v: number) => HEIGHT - 8 - (v / maxY) * (HEIGHT - 16);
  const path = (points: { t: number; v: number }[]) =>
    points
      .map((p, i) => `${i === 0 ? "M" : "L"}${x(p.t).toFixed(1)} ${y(p.v).toFixed(1)}`)
      .join(" ");

  const stepPath = $derived(path(step.samples.map((s) => ({ t: s.t, v: s.pos }))));
  // The walking subject is scaled to the same axis (it travels 5× further in 3 s).
  const walkTarget = $derived(path(walk.samples.map((s) => ({ t: s.t, v: s.target / 5 }))));
  const walkPath = $derived(path(walk.samples.map((s) => ({ t: s.t, v: s.pos / 5 }))));
</script>

<figure class="space-y-1.5">
  <svg
    viewBox="0 0 {WIDTH} {HEIGHT}"
    class="w-full rounded-md bg-studio-950"
    role="img"
    aria-label="Gimbal response curve"
  >
    {#each [0.5, 1, 1.5, 2, 2.5] as t (t)}
      <line x1={x(t)} x2={x(t)} y1="0" y2={HEIGHT} stroke="var(--color-studio-800)" />
    {/each}
    <line
      x1="0"
      x2={WIDTH}
      y1={y(1)}
      y2={y(1)}
      stroke="var(--color-studio-600)"
      stroke-dasharray="3 3"
    />
    <path d={walkTarget} fill="none" stroke="var(--color-studio-500)" stroke-dasharray="2 3" />
    <path d={walkPath} fill="none" stroke="var(--color-led-amber)" stroke-width="1.5" />
    <path d={stepPath} fill="none" stroke="var(--color-frame-green)" stroke-width="2" />
  </svg>
  <figcaption class="flex flex-wrap gap-x-3 gap-y-0.5 text-[11px] text-studio-400">
    <span><span class="text-frame-green">━</span> subject jumps ¼ frame</span>
    <span><span class="text-led-amber">━</span> walking subject</span>
    <span class="ml-auto font-mono">
      settles {step.settleSec !== null ? `${step.settleSec.toFixed(2)} s` : "> 3 s"} · overshoot
      {(step.overshoot * 100).toFixed(0)}%
    </span>
  </figcaption>
</figure>
