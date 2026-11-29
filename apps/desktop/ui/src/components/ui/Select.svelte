<script lang="ts" generics="T extends string | number | null">
  interface Props {
    label?: string;
    value: T;
    options: readonly { value: T; label: string }[];
    hint?: string;
    disabled?: boolean;
    onchange: (value: T) => void;
  }

  let { label, value, options, hint, disabled = false, onchange }: Props = $props();

  const id = $props.id();
  const selected = $derived(options.findIndex((o) => o.value === value));
</script>

<div class="space-y-1" title={hint}>
  {#if label}<label for={id} class="block text-xs text-studio-300">{label}</label>{/if}
  <select
    {id}
    class="input"
    {disabled}
    value={selected}
    onchange={(e) => {
      const option = options[Number(e.currentTarget.value)];
      if (option) onchange(option.value);
    }}
  >
    {#if selected < 0}<option value={-1} disabled>—</option>{/if}
    {#each options as option, index (index)}
      <option value={index}>{option.label}</option>
    {/each}
  </select>
</div>
