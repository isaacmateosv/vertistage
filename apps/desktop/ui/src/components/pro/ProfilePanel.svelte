<script lang="ts">
  import { studio } from "../../lib/studio.svelte";
  import Icon from "../Icon.svelte";
</script>

<label class="block space-y-1">
  <span class="text-xs text-studio-300">Profile name</span>
  <input
    class="input"
    value={studio.profile.name}
    onchange={(e) =>
      studio.updateProfile((p) => (p.name = e.currentTarget.value.trim() || "Untitled"))}
  />
</label>
<label class="block space-y-1">
  <span class="text-xs text-studio-300">Notes</span>
  <textarea
    class="input h-16 resize-none text-xs"
    placeholder="e.g. Sunday service, main camera, balcony"
    value={studio.profile.description}
    onchange={(e) => studio.updateProfile((p) => (p.description = e.currentTarget.value))}
  ></textarea>
</label>
<div class="grid grid-cols-2 gap-2">
  <button type="button" class="btn text-xs" onclick={() => studio.importProfile()}>
    <Icon name="upload" size={13} /> Import Profile
  </button>
  <button type="button" class="btn text-xs" onclick={() => studio.exportProfile()}>
    <Icon name="download" size={13} /> Export Profile
  </button>
</div>
<p class="hint">
  A <span class="font-mono">.vertistage.json</span> file holds the Red Zone, presets, lock, physics and
  encoding. Positions are fractions of the picture, so it fits 720p, 1080p and 4K sources alike.
</p>
