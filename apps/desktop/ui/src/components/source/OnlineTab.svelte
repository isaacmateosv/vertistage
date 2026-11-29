<script lang="ts">
  import { formatBytes, formatTimecode } from "../../lib/format";
  import { studio } from "../../lib/studio.svelte";
  import Icon from "../Icon.svelte";
  import Select from "../ui/Select.svelte";
  import ClipTrimmer from "./ClipTrimmer.svelte";

  const online = $derived(studio.probe?.kind === "online" ? studio.probe.media : null);
  const stream = $derived(studio.probe?.kind === "stream" ? studio.probe : null);
  const resolverMissing = $derived(
    studio.backend && studio.status !== null && !studio.status.ytDlp,
  );
  const qualities = $derived([
    { value: null, label: "Best available" },
    ...(online?.qualities ?? []).map((q) => ({ value: q.format, label: q.label })),
  ]);
</script>

<form
  class="space-y-2"
  onsubmit={(e) => {
    e.preventDefault();
    void studio.probeUrl();
  }}
>
  <label class="field-label block" for="online-url">Video or stream link</label>
  <div class="flex gap-1.5">
    <input
      id="online-url"
      class="input"
      type="url"
      placeholder="https://youtube.com/watch?v=…  ·  rtsp://…  ·  srt://…"
      autocomplete="off"
      spellcheck="false"
      bind:value={studio.onlineUrl}
    />
    <button
      type="submit"
      class="btn btn-primary"
      disabled={!studio.onlineUrl.trim() ||
        studio.probing ||
        (studio.running && studio.outputsActive)}
    >
      {studio.probing ? "…" : "Load"}
    </button>
  </div>
  <p class="hint">
    YouTube, Twitch, Vimeo, Facebook, Kick, X, HLS (.m3u8), DASH, RTSP, SRT and RTMP.
  </p>
</form>

{#if resolverMissing}
  <div class="panel space-y-2 border-led-amber/50 p-3">
    <p class="text-xs text-studio-200">
      Links to video sites need the online link resolver (yt-dlp). Direct stream addresses work
      without it.
    </p>
    <button
      type="button"
      class="btn w-full"
      disabled={studio.resolverProgress !== null}
      onclick={() => studio.installResolver()}
    >
      <Icon name="download" />
      {studio.resolverProgress !== null
        ? `Installing… ${formatBytes(studio.resolverProgress)}`
        : "Install Online Link Resolver"}
    </button>
  </div>
{/if}

{#if studio.probeError}
  <p class="rounded-lg border border-zone-red/40 bg-zone-red/10 p-3 text-xs text-studio-200">
    {studio.probeError}
  </p>
{/if}

{#if online}
  <div class="panel overflow-hidden">
    {#if online.thumbnail}
      <img
        src={online.thumbnail}
        alt=""
        class="aspect-video w-full object-cover"
        referrerpolicy="no-referrer"
        draggable="false"
      />
    {/if}
    <div class="space-y-1 p-3">
      <div class="flex items-start gap-2">
        <p class="min-w-0 flex-1 text-sm leading-snug font-medium">{online.title}</p>
        {#if online.isLive}
          <span class="badge badge-live shrink-0">Live</span>
        {:else if online.durationSec}
          <span class="chip shrink-0">{formatTimecode(online.durationSec)}</span>
        {/if}
      </div>
      <p class="text-xs text-studio-400">
        {online.uploader ?? online.extractor}
      </p>
    </div>
  </div>
  {#if online.isLive}
    <Select
      label="Stream quality"
      value={studio.quality}
      options={qualities}
      hint="Lower qualities use less bandwidth; tracking works well from 720p"
      onchange={(v) => (studio.quality = v)}
    />
    <p class="hint">Start the preview to set up the Red Zone, then go live into OBS.</p>
  {/if}
{:else if stream}
  <div class="panel space-y-1 p-3">
    <div class="flex items-center gap-2">
      <p class="min-w-0 flex-1 truncate font-mono text-xs" title={stream.url}>{stream.url}</p>
      {#if stream.live}<span class="badge badge-live">Live</span>{/if}
    </div>
    {#if stream.info}
      <p class="font-mono text-[11px] text-studio-400">
        {stream.info.width}×{stream.info.height} · {stream.info.fps.toFixed(2)} fps · {stream.info
          .videoCodec}
      </p>
    {/if}
  </div>
{/if}

{#if studio.duration && !studio.isLiveSource}
  <ClipTrimmer duration={studio.duration} />
  <p class="hint">Only the part between In and Out is downloaded and reframed.</p>
{/if}

<p class="hint">Only reframe content you have the right to use.</p>
