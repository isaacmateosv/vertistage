<script lang="ts">
  import { readManual } from "../lib/api";
  import { renderManual, type ManualHeading } from "../lib/markdown";
  import { studio } from "../lib/studio.svelte";
  import Modal from "./ui/Modal.svelte";

  let html = $state("");
  let headings = $state<ManualHeading[]>([]);
  let error = $state<string | null>(null);
  let body: HTMLElement | undefined = $state();

  $effect(() => {
    if (!studio.manualOpen || html || !studio.backend) return;
    readManual()
      .then((markdown) => {
        const rendered = renderManual(markdown);
        html = rendered.html;
        headings = rendered.headings;
      })
      .catch((err: unknown) => (error = String(err)));
  });

  function jump(id: string): void {
    body
      ?.querySelector(`#${CSS.escape(id)}`)
      ?.scrollIntoView({ behavior: "smooth", block: "start" });
  }
</script>

<Modal
  open={studio.manualOpen}
  title="User Manual"
  wide
  onclose={() => (studio.manualOpen = false)}
>
  <div class="flex h-[76vh]">
    <nav
      class="w-56 shrink-0 overflow-y-auto border-r border-studio-700 p-3"
      aria-label="Manual sections"
    >
      {#each headings as heading (heading.id)}
        <button
          type="button"
          class="block w-full truncate rounded px-2 py-1 text-left text-xs hover:bg-studio-800"
          class:pl-5={heading.level === 3}
          class:text-studio-200={heading.level === 2}
          class:text-studio-400={heading.level === 3}
          onclick={() => jump(heading.id)}
        >
          {heading.text}
        </button>
      {/each}
    </nav>
    <article bind:this={body} class="manual min-w-0 flex-1 overflow-y-auto px-8 py-6 select-text">
      {#if error}
        <p class="text-sm text-zone-red">{error}</p>
      {:else if !studio.backend}
        <p class="hint">The manual is bundled with the desktop app.</p>
      {:else}
        <!-- eslint-disable-next-line svelte/no-at-html-tags -- bundled manual, sanitized by DOMPurify -->
        {@html html}
      {/if}
    </article>
  </div>
</Modal>
