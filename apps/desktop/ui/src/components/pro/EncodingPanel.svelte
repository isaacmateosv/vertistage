<script lang="ts">
  import { OUTPUT_WIDTHS, outputSize } from "../../lib/geometry";
  import { studio } from "../../lib/studio.svelte";
  import type { AudioMode, EncoderPreference, ScaleQuality } from "../../lib/types";
  import Select from "../ui/Select.svelte";
  import Slider from "../ui/Slider.svelte";

  const o = $derived(studio.profile.output);

  const widths = $derived(
    OUTPUT_WIDTHS.map((w) => {
      const size = outputSize(studio.profile.aspect, w.width);
      return { value: w.width, label: `${w.label} · ${size.width}×${size.height}` };
    }),
  );
  const FPS: { value: number | null; label: string }[] = [
    { value: null, label: "Same as the source" },
    { value: 24, label: "24 fps" },
    { value: 25, label: "25 fps" },
    { value: 30, label: "30 fps" },
    { value: 50, label: "50 fps" },
    { value: 60, label: "60 fps" },
  ];
  const QUALITY: { value: ScaleQuality; label: string }[] = [
    { value: "fast", label: "Fast (bilinear)" },
    { value: "balanced", label: "Balanced" },
    { value: "best", label: "Best (Lanczos)" },
  ];
  const ENCODERS: { value: EncoderPreference; label: string }[] = [
    { value: "auto", label: "Auto (hardware first)" },
    { value: "videotoolbox", label: "Apple VideoToolbox" },
    { value: "nvenc", label: "NVIDIA NVENC" },
    { value: "amf", label: "AMD AMF" },
    { value: "qsv", label: "Intel Quick Sync" },
    { value: "vaapi", label: "VA-API (Linux)" },
    { value: "openh264", label: "OpenH264 (software, bundled)" },
    { value: "x264", label: "x264 (software, system FFmpeg)" },
  ];
  const AUDIO: { value: AudioMode; label: string }[] = [
    { value: "passthrough", label: "Copy the original audio" },
    { value: "aac", label: "Re-encode to AAC" },
    { value: "none", label: "No audio" },
  ];
</script>

<Select
  label="Resolution"
  value={o.width}
  options={widths}
  onchange={(v) => studio.updateProfile((p) => (p.output.width = v))}
/>
<Select
  label="Frame rate (exports)"
  value={o.fpsCap}
  options={FPS}
  onchange={(v) => studio.updateProfile((p) => (p.output.fpsCap = v))}
/>
<Select
  label="Scaling quality"
  value={o.scaleQuality}
  options={QUALITY}
  onchange={(v) => studio.updateProfile((p) => (p.output.scaleQuality = v))}
/>
<Select
  label="Video encoder"
  value={o.encoder}
  options={ENCODERS}
  hint="Unavailable encoders fall back to the next working one"
  onchange={(v) => studio.updateProfile((p) => (p.output.encoder = v))}
/>
<Slider
  label="Bitrate"
  value={o.bitrateKbps}
  min={2000}
  max={80000}
  step={500}
  scale={0.001}
  digits={1}
  unit=" Mbps"
  onchange={(v) => studio.updateProfile((p) => (p.output.bitrateKbps = v))}
/>
<Select
  label="Audio"
  value={o.audio}
  options={AUDIO}
  onchange={(v) => studio.updateProfile((p) => (p.output.audio = v))}
/>
<Slider
  label="Audio delay"
  value={o.audioOffsetMs}
  min={-1000}
  max={1000}
  step={10}
  digits={0}
  unit=" ms"
  hint="Positive values delay the audio (lip-sync for exports)"
  onchange={(v) => studio.updateProfile((p) => (p.output.audioOffsetMs = v))}
/>
