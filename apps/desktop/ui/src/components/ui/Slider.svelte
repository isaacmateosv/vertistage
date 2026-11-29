<script lang="ts">
  interface Props {
    label: string;
    value: number;
    min: number;
    max: number;
    step?: number;
    /** Multiplier for the displayed value (e.g. 100 for percentages). */
    scale?: number;
    digits?: number;
    unit?: string;
    hint?: string;
    disabled?: boolean;
    onchange: (value: number) => void;
  }

  let {
    label,
    value,
    min,
    max,
    step = 0.01,
    scale = 1,
    digits = 2,
    unit = "",
    hint,
    disabled = false,
    onchange,
  }: Props = $props();

  const id = $props.id();
</script>

<div class="space-y-1" title={hint}>
  <div class="flex items-baseline justify-between gap-2">
    <label for={id} class="text-xs text-studio-300">{label}</label>
    <span class="font-mono text-[11px] text-studio-100 tabular-nums">
      {(value * scale).toFixed(digits)}{unit}
    </span>
  </div>
  <input
    {id}
    type="range"
    class="slider"
    {min}
    {max}
    {step}
    {value}
    {disabled}
    oninput={(e) => onchange(Number(e.currentTarget.value))}
  />
</div>
