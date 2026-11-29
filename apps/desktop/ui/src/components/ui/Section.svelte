<script lang="ts">
  import type { Snippet } from "svelte";

  import Icon, { type IconName } from "../Icon.svelte";

  interface Props {
    title: string;
    icon?: IconName;
    open?: boolean;
    badge?: string;
    children: Snippet;
  }

  let { title, icon, open = $bindable(false), badge, children }: Props = $props();
  const id = $props.id();
</script>

<section class="border-b border-studio-700">
  <button
    type="button"
    class="flex w-full items-center gap-2 px-4 py-2.5 text-left hover:bg-studio-800/60"
    aria-expanded={open}
    aria-controls={id}
    onclick={() => (open = !open)}
  >
    {#if icon}<Icon name={icon} size={15} class="text-studio-400" />{/if}
    <span class="flex-1 text-xs font-semibold tracking-wide text-studio-200 uppercase">
      {title}
    </span>
    {#if badge}<span class="chip">{badge}</span>{/if}
    <Icon name={open ? "chevronUp" : "chevronDown"} size={14} class="text-studio-400" />
  </button>
  {#if open}
    <div {id} class="space-y-3 px-4 pt-1 pb-4">{@render children()}</div>
  {/if}
</section>
