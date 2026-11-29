<script lang="ts">
  import { describeError, sessionSecrets, setSessionSecrets } from "../../lib/api";
  import { formatBytes } from "../../lib/format";
  import { studio } from "../../lib/studio.svelte";
  import type { SecretsStatus } from "../../lib/types";
  import Icon from "../Icon.svelte";
  import Select from "../ui/Select.svelte";

  const BROWSERS: { value: string | null; label: string }[] = [
    { value: null, label: "Don't use browser cookies" },
    ...["chrome", "firefox", "safari", "edge", "brave", "chromium", "opera", "vivaldi"].map(
      (b) => ({
        value: b,
        label: b[0]?.toUpperCase() + b.slice(1),
      }),
    ),
  ];

  let browser = $state<string | null>(null);
  let headerText = $state("");
  let current = $state<SecretsStatus | null>(null);
  let error = $state<string | null>(null);

  $effect(() => {
    if (!studio.backend) return;
    sessionSecrets()
      .then((s) => {
        current = s;
        browser = s.cookiesFromBrowser;
      })
      .catch(() => undefined);
  });

  function parseHeaders(text: string): [string, string][] {
    return text
      .split("\n")
      .map((line) => line.trim())
      .filter(Boolean)
      .map((line) => {
        const at = line.indexOf(":");
        return at > 0
          ? ([line.slice(0, at).trim(), line.slice(at + 1).trim()] as [string, string])
          : null;
      })
      .filter((h): h is [string, string] => h !== null);
  }

  async function apply(): Promise<void> {
    try {
      current = await setSessionSecrets(browser, parseHeaders(headerText));
      headerText = "";
      error = null;
      studio.toast("success", "Applied for this session", "Nothing is saved to disk.");
    } catch (err) {
      error = describeError(err);
    }
  }

  async function clear(): Promise<void> {
    browser = null;
    headerText = "";
    current = await setSessionSecrets(null, []).catch(() => current);
  }
</script>

<div class="flex items-center gap-2">
  <span class="min-w-0 flex-1 truncate font-mono text-[11px] text-studio-300">
    {studio.status?.ytDlp ? `yt-dlp ${studio.status.ytDlp}` : "Resolver not installed"}
  </span>
  <button
    type="button"
    class="btn px-2 py-1 text-xs"
    disabled={studio.resolverProgress !== null}
    onclick={() => studio.installResolver()}
  >
    <Icon name="refresh" size={13} />
    {studio.resolverProgress !== null
      ? formatBytes(studio.resolverProgress)
      : studio.status?.ytDlp
        ? "Update Resolver"
        : "Install Resolver"}
  </button>
</div>
<p class="hint">Sites change often — update the resolver when a link stops working.</p>

<h4 class="field-label pt-2">Private streams you own</h4>
<Select
  label="Sign in with cookies from"
  value={browser}
  options={BROWSERS}
  onchange={(v) => (browser = v)}
/>
<label class="block space-y-1">
  <span class="text-xs text-studio-300">Extra HTTP headers (Name: value, one per line)</span>
  <textarea
    class="input h-16 resize-none font-mono text-[11px]"
    spellcheck="false"
    autocomplete="off"
    placeholder="Authorization: Bearer …"
    bind:value={headerText}></textarea>
</label>
{#if current && (current.cookiesFromBrowser || current.headerNames.length > 0)}
  <p class="text-[11px] text-studio-300">
    Active: {current.cookiesFromBrowser ? `${current.cookiesFromBrowser} cookies` : "no cookies"}
    {#if current.headerNames.length}· headers {current.headerNames.join(", ")}{/if}
  </p>
{/if}
{#if error}<p class="text-xs text-zone-red">{error}</p>{/if}
<div class="flex gap-2">
  <button type="button" class="btn flex-1 text-xs" onclick={apply}>Apply for this session</button>
  <button type="button" class="btn btn-ghost text-xs" onclick={clear}>Clear</button>
</div>
<p class="hint">
  Kept in memory only: never logged or saved into profiles, queues or settings. Applies to probing,
  live sources and single exports.
</p>
