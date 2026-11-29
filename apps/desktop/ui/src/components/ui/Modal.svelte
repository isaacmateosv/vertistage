<script lang="ts">
  import type { Snippet } from "svelte";

  import Icon from "../Icon.svelte";

  interface Props {
    open: boolean;
    title: string;
    wide?: boolean;
    onclose: () => void;
    children: Snippet;
    footer?: Snippet;
  }

  let { open, title, wide = false, onclose, children, footer }: Props = $props();
  let dialog: HTMLDialogElement | undefined = $state();

  // The native <dialog> handles focus trapping and Escape.
  $effect(() => {
    if (!dialog) return;
    if (open && !dialog.open) dialog.showModal();
    else if (!open && dialog.open) dialog.close();
  });
</script>

<dialog
  bind:this={dialog}
  {onclose}
  aria-label={title}
  class="m-auto max-h-[86vh] w-[92vw] overflow-hidden rounded-xl border border-studio-600 bg-studio-850 p-0 text-studio-100 shadow-2xl shadow-black/60 backdrop:bg-black/65 {wide
    ? 'max-w-5xl'
    : 'max-w-xl'}"
>
  {#if open}
    <div class="flex max-h-[86vh] flex-col">
      <header class="flex items-center gap-3 border-b border-studio-700 px-5 py-3">
        <h2 class="flex-1 text-sm font-semibold">{title}</h2>
        <button type="button" class="icon-btn" aria-label="Close" onclick={onclose}>
          <Icon name="close" />
        </button>
      </header>
      <div class="min-h-0 flex-1 overflow-y-auto">{@render children()}</div>
      {#if footer}
        <footer class="flex justify-end gap-2 border-t border-studio-700 px-5 py-3">
          {@render footer()}
        </footer>
      {/if}
    </div>
  {/if}
</dialog>
