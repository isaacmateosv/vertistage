<script lang="ts">
  interface Props {
    label: string;
    checked: boolean;
    hint?: string;
    disabled?: boolean;
    onchange: (checked: boolean) => void;
  }

  let { label, checked, hint, disabled = false, onchange }: Props = $props();
</script>

<label class="flex cursor-pointer items-start justify-between gap-3" class:opacity-50={disabled}>
  <span class="min-w-0">
    <span class="block text-xs text-studio-200">{label}</span>
    {#if hint}<span class="hint block">{hint}</span>{/if}
  </span>
  <input
    type="checkbox"
    role="switch"
    class="toggle"
    {checked}
    {disabled}
    onchange={(e) => onchange(e.currentTarget.checked)}
  />
</label>

<style>
  .toggle {
    appearance: none;
    position: relative;
    flex-shrink: 0;
    width: 2rem;
    height: 1.125rem;
    margin-top: 0.05rem;
    border-radius: 9999px;
    background-color: var(--color-studio-600);
    transition: background-color 120ms;
  }

  .toggle::after {
    content: "";
    position: absolute;
    top: 0.125rem;
    left: 0.125rem;
    width: 0.875rem;
    height: 0.875rem;
    border-radius: 9999px;
    background-color: var(--color-studio-100);
    transition: transform 120ms;
  }

  .toggle:checked {
    background-color: var(--color-led-blue);
  }

  .toggle:checked::after {
    transform: translateX(0.875rem);
  }

  .toggle:focus-visible {
    outline: 2px solid var(--color-led-blue);
    outline-offset: 2px;
  }
</style>
