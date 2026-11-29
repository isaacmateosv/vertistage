<script lang="ts">
  import { open } from "@tauri-apps/plugin-dialog";

  import { describeError, importModel } from "../../lib/api";
  import { baseName } from "../../lib/format";
  import { studio } from "../../lib/studio.svelte";
  import type { ExecutionProvider } from "../../lib/types";
  import Icon from "../Icon.svelte";
  import ModelDownload from "../ModelDownload.svelte";
  import Select from "../ui/Select.svelte";
  import Slider from "../ui/Slider.svelte";

  const d = $derived(studio.profile.detector);
  const t = $derived(studio.profile.tracker);

  const models = $derived.by(() => {
    const installed = (studio.status?.models ?? []).map((m) => ({ value: m.id, label: m.id }));
    const options = [{ value: "none", label: "No AI — fixed framing" }, ...installed];
    if (!options.some((o) => o.value === d.model)) {
      options.push({ value: d.model, label: `${d.model} (not installed)` });
    }
    return options;
  });

  const providers = $derived.by(() => {
    const list: { value: ExecutionProvider; label: string }[] = (
      studio.status?.providers ?? []
    ).map((p) => ({ value: p.id, label: p.label }));
    return list.length > 0 ? list : [{ value: "auto" as const, label: "Auto" }];
  });

  const SIZES = [320, 416, 480, 640, 800, 960, 1280].map((s) => ({ value: s, label: `${s} px` }));

  async function addModel(): Promise<void> {
    const path = await open({
      title: "Import an ONNX detection model",
      filters: [{ name: "ONNX model", extensions: ["onnx"] }],
    });
    if (typeof path !== "string") return;
    try {
      const installed = await importModel(path);
      await studio.refreshStatus();
      const id = baseName(installed).replace(/\.onnx$/i, "");
      studio.updateProfile((p) => (p.detector.model = id));
      studio.toast("success", "Model imported", id);
    } catch (err) {
      studio.toast("error", "Model not imported", describeError(err));
    }
  }
</script>

<div class="flex items-end gap-2">
  <div class="min-w-0 flex-1">
    <Select
      label="Detection model"
      value={d.model}
      options={models}
      onchange={(v) => studio.updateProfile((p) => (p.detector.model = v))}
    />
  </div>
  <button
    type="button"
    class="btn px-2"
    title="Import an ONNX model"
    aria-label="Import an ONNX model"
    onclick={addModel}
  >
    <Icon name="upload" size={14} />
  </button>
</div>
<ModelDownload />
<Select
  label="Hardware"
  value={d.executionProvider}
  options={providers}
  hint="Auto picks CoreML on Apple Silicon, DirectML/CUDA on Windows, else the CPU"
  onchange={(v) => studio.updateProfile((p) => (p.detector.executionProvider = v))}
/>
<Select
  label="Input size"
  value={d.inputSize}
  options={SIZES}
  hint="320 is fastest; 640+ finds small, distant people"
  onchange={(v) => studio.updateProfile((p) => (p.detector.inputSize = v))}
/>
<Slider
  label="Analysis rate"
  value={d.maxHz}
  min={5}
  max={60}
  step={1}
  digits={0}
  unit=" Hz"
  hint="How often the AI looks at the picture; the gimbal still renders at 60 FPS"
  onchange={(v) => studio.updateProfile((p) => (p.detector.maxHz = v))}
/>
<Slider
  label="Confidence"
  value={d.confidence}
  min={0.05}
  max={0.95}
  scale={100}
  digits={0}
  unit="%"
  hint="Raise it if posters or empty chairs get tracked"
  onchange={(v) => studio.updateProfile((p) => (p.detector.confidence = v))}
/>
<Slider
  label="Overlap suppression (NMS IoU)"
  value={d.nmsIou}
  min={0.1}
  max={0.9}
  onchange={(v) => studio.updateProfile((p) => (p.detector.nmsIou = v))}
/>
<Slider
  label="Max detections"
  value={d.maxDetections}
  min={1}
  max={200}
  step={1}
  digits={0}
  onchange={(v) => studio.updateProfile((p) => (p.detector.maxDetections = v))}
/>

<h4 class="field-label pt-2">Tracker</h4>
<Slider
  label="Track threshold (high)"
  value={t.highThreshold}
  min={0.1}
  max={0.95}
  onchange={(v) => studio.updateProfile((p) => (p.tracker.highThreshold = v))}
/>
<Slider
  label="Recovery threshold (low)"
  value={t.lowThreshold}
  min={0.01}
  max={0.5}
  onchange={(v) => studio.updateProfile((p) => (p.tracker.lowThreshold = v))}
/>
<Slider
  label="New person threshold"
  value={t.newTrackThreshold}
  min={0.1}
  max={0.95}
  onchange={(v) => studio.updateProfile((p) => (p.tracker.newTrackThreshold = v))}
/>
<Slider
  label="Match IoU"
  value={t.matchIou}
  min={0.05}
  max={0.9}
  onchange={(v) => studio.updateProfile((p) => (p.tracker.matchIou = v))}
/>
<Slider
  label="Forget lost people after"
  value={t.lostTimeoutMs}
  min={200}
  max={10000}
  step={100}
  scale={0.001}
  digits={1}
  unit=" s"
  onchange={(v) => studio.updateProfile((p) => (p.tracker.lostTimeoutMs = v))}
/>
