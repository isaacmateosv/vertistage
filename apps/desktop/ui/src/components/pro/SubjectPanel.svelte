<script lang="ts">
  import { studio } from "../../lib/studio.svelte";
  import type { AutoStrategy, FallbackAction, HsvRange } from "../../lib/types";
  import Select from "../ui/Select.svelte";
  import Slider from "../ui/Slider.svelte";

  const s = $derived(studio.profile.subject);
  const lock = $derived(s.colorLock);

  const STRATEGIES: { value: AutoStrategy; label: string }[] = [
    { value: "balanced", label: "Balanced (size, confidence, centre)" },
    { value: "largest", label: "Largest person" },
    { value: "highestConfidence", label: "Most confident detection" },
    { value: "closestToCenter", label: "Closest to the zone centre" },
  ];

  const FALLBACKS: { value: FallbackAction; label: string }[] = [
    { value: "holdPosition", label: "Stay where it is" },
    { value: "returnToCenter", label: "Return to the zone centre" },
    { value: "switchToNextSubject", label: "Switch to the next person" },
    { value: "homeAnchor", label: "Go to the home anchor" },
  ];

  function setRange(key: keyof HsvRange, value: number): void {
    studio.updateProfile((p) => {
      if (p.subject.colorLock) p.subject.colorLock.range[key] = value;
    });
  }
</script>

<Select
  label="Automatic subject choice"
  value={s.autoStrategy}
  options={STRATEGIES}
  onchange={(v) => studio.updateProfile((p) => (p.subject.autoStrategy = v))}
/>

<h4 class="field-label pt-2">Outfit colour lock</h4>
{#if lock}
  <Slider
    label="Hue"
    value={lock.range.hue}
    min={0}
    max={359}
    step={1}
    digits={0}
    unit="°"
    onchange={(v) => setRange("hue", v)}
  />
  <Slider
    label="Hue tolerance"
    value={lock.range.hueTolerance}
    min={2}
    max={90}
    step={1}
    digits={0}
    unit="°"
    onchange={(v) => setRange("hueTolerance", v)}
  />
  <div class="grid grid-cols-2 gap-3">
    <Slider
      label="Saturation min"
      value={lock.range.satMin}
      min={0}
      max={1}
      onchange={(v) => setRange("satMin", v)}
    />
    <Slider
      label="Saturation max"
      value={lock.range.satMax}
      min={0}
      max={1}
      onchange={(v) => setRange("satMax", v)}
    />
    <Slider
      label="Brightness min"
      value={lock.range.valMin}
      min={0}
      max={1}
      onchange={(v) => setRange("valMin", v)}
    />
    <Slider
      label="Brightness max"
      value={lock.range.valMax}
      min={0}
      max={1}
      onchange={(v) => setRange("valMax", v)}
    />
  </div>
  <Slider
    label="Minimum colour coverage"
    value={lock.minRatio}
    min={0.02}
    max={0.8}
    scale={100}
    digits={0}
    unit="%"
    hint="Share of the torso that must match the colour"
    onchange={(v) =>
      studio.updateProfile((p) => {
        if (p.subject.colorLock) p.subject.colorLock.minRatio = v;
      })}
  />
  <button type="button" class="btn w-full text-xs" onclick={() => studio.lock({ type: "auto" })}>
    Clear the outfit lock
  </button>
{:else}
  <p class="hint">Use “Pick Outfit Color” on the canvas and click the subject's clothing.</p>
{/if}

<h4 class="field-label pt-2">Re-identification</h4>
<Slider
  label="Remember a lost subject for"
  value={s.reidWindowMs}
  min={0}
  max={15000}
  step={250}
  scale={0.001}
  digits={1}
  unit=" s"
  onchange={(v) => studio.updateProfile((p) => (p.subject.reidWindowMs = v))}
/>
<Slider
  label="Re-ID similarity"
  value={s.reidMinSimilarity}
  min={0.3}
  max={0.95}
  onchange={(v) => studio.updateProfile((p) => (p.subject.reidMinSimilarity = v))}
/>
<Slider
  label="Switch margin"
  value={s.switchMargin}
  min={1}
  max={3}
  step={0.05}
  digits={2}
  unit="×"
  hint="How much better another person must score before the frame switches"
  onchange={(v) => studio.updateProfile((p) => (p.subject.switchMargin = v))}
/>
<Slider
  label="Switch delay"
  value={s.switchDwellMs}
  min={0}
  max={3000}
  step={50}
  scale={0.001}
  digits={2}
  unit=" s"
  onchange={(v) => studio.updateProfile((p) => (p.subject.switchDwellMs = v))}
/>

<h4 class="field-label pt-2">When the subject is lost</h4>
<Slider
  label="Hold the shot for"
  value={s.fallback.holdMs}
  min={0}
  max={10000}
  step={100}
  scale={0.001}
  digits={1}
  unit=" s"
  onchange={(v) => studio.updateProfile((p) => (p.subject.fallback.holdMs = v))}
/>
<Select
  label="Then"
  value={s.fallback.action}
  options={FALLBACKS}
  onchange={(v) => studio.updateProfile((p) => (p.subject.fallback.action = v))}
/>
{#if s.fallback.action === "homeAnchor" && !s.fallback.home}
  <p class="hint text-led-amber">Set the home anchor with the home tool on the canvas.</p>
{/if}
