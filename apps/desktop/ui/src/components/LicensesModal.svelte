<script lang="ts">
  import { describeError, readLicenses } from "../lib/api";
  import { renderManual } from "../lib/markdown";
  import { studio } from "../lib/studio.svelte";
  import type { LicenseTexts } from "../lib/types";
  import Modal from "./ui/Modal.svelte";

  type Tab = "overview" | "license" | "third-party" | "authors";
  const TABS: { id: Tab; label: string }[] = [
    { id: "overview", label: "Overview" },
    { id: "license", label: "VertiStage licence" },
    { id: "third-party", label: "Third-party notices" },
    { id: "authors", label: "Authors" },
  ];

  let tab = $state<Tab>("overview");
  let texts = $state.raw<LicenseTexts | null>(null);
  let error = $state<string | null>(null);
  // Rendering the third-party notices (≈1.4 MB) is done once, on first view.
  const cache: Partial<Record<Tab, string>> = {};

  $effect(() => {
    if (!studio.licensesOpen || texts || !studio.backend) return;
    readLicenses()
      .then((t) => (texts = t))
      .catch((err: unknown) => (error = describeError(err)));
  });

  const html = $derived.by(() => {
    if (!texts || tab === "license") return "";
    const cached = cache[tab];
    if (cached !== undefined) return cached;
    const source =
      tab === "overview" ? texts.licensing : tab === "authors" ? texts.authors : texts.thirdParty;
    const rendered = renderManual(source, { inPageLinks: tab === "third-party" }).html;
    cache[tab] = rendered;
    return rendered;
  });
</script>

<Modal
  open={studio.licensesOpen}
  title="Licences"
  wide
  onclose={() => (studio.licensesOpen = false)}
>
  <div class="flex h-[76vh] flex-col">
    <div
      class="flex gap-1 border-b border-studio-700 px-4"
      role="tablist"
      aria-label="Licence documents"
    >
      {#each TABS as t (t.id)}
        <button
          type="button"
          role="tab"
          class="tab flex-none px-3"
          aria-selected={tab === t.id}
          onclick={() => (tab = t.id)}
        >
          {t.label}
        </button>
      {/each}
    </div>
    <div class="min-h-0 flex-1 overflow-y-auto px-8 py-6 select-text" role="tabpanel">
      {#if error}
        <p class="text-sm text-zone-red">{error}</p>
      {:else if !studio.backend}
        <p class="hint">The licences are bundled with the desktop app.</p>
      {:else if !texts}
        <p class="hint">Loading…</p>
      {:else if tab === "license"}
        <pre
          class="font-mono text-xs leading-relaxed whitespace-pre-wrap text-studio-200">{texts.license}</pre>
      {:else}
        <article class="manual">
          <!-- eslint-disable-next-line svelte/no-at-html-tags -- bundled documents, sanitized by DOMPurify -->
          {@html html}
        </article>
      {/if}
    </div>
  </div>
</Modal>
