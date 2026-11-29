<script lang="ts">
  import { studio } from "../../lib/studio.svelte";
  import Slider from "../ui/Slider.svelte";
  import Toggle from "../ui/Toggle.svelte";
  import ResponseCurve from "./ResponseCurve.svelte";

  const g = $derived(studio.profile.gimbal);
  const cut = $derived(studio.profile.sceneCut);
</script>

<ResponseCurve />
<Slider
  label="Dead zone"
  value={g.deadzone}
  min={0}
  max={0.45}
  scale={100}
  digits={0}
  unit="% of frame"
  hint="How far the subject may move before the frame follows (bigger = calmer)"
  onchange={(v) => studio.updateProfile((p) => (p.gimbal.deadzone = v))}
/>
<Slider
  label="Follow strength (Kp)"
  value={g.kp}
  min={0.2}
  max={20}
  step={0.1}
  digits={1}
  hint="How quickly the frame catches up (smaller = smoother, more lag)"
  onchange={(v) => studio.updateProfile((p) => (p.gimbal.kp = v))}
/>
<Slider
  label="Drift correction (Ki)"
  value={g.ki}
  min={0}
  max={5}
  step={0.05}
  onchange={(v) => studio.updateProfile((p) => (p.gimbal.ki = v))}
/>
<Slider
  label="Damping (Kd)"
  value={g.kd}
  min={0}
  max={2}
  step={0.01}
  onchange={(v) => studio.updateProfile((p) => (p.gimbal.kd = v))}
/>
<Slider
  label="Feed-forward"
  value={g.feedforward}
  min={0}
  max={1}
  scale={100}
  digits={0}
  unit="%"
  hint="Anticipates walking subjects so they don't drift off-centre"
  onchange={(v) => studio.updateProfile((p) => (p.gimbal.feedforward = v))}
/>
<Slider
  label="Max pan speed"
  value={g.maxSpeed}
  min={0.05}
  max={3}
  digits={2}
  unit=" frame/s"
  hint="Caps whip pans after a false detection"
  onchange={(v) => studio.updateProfile((p) => (p.gimbal.maxSpeed = v))}
/>
<Slider
  label="Max acceleration"
  value={g.maxAccel}
  min={0.1}
  max={10}
  step={0.05}
  digits={2}
  unit=" frame/s²"
  onchange={(v) => studio.updateProfile((p) => (p.gimbal.maxAccel = v))}
/>
<Slider
  label="Vertical headroom"
  value={g.headroom}
  min={-0.3}
  max={0.3}
  scale={100}
  digits={0}
  unit="%"
  hint="Shifts the subject up or down when the crop can move vertically"
  onchange={(v) => studio.updateProfile((p) => (p.gimbal.headroom = v))}
/>
<Slider
  label="Fallback glide speed"
  value={g.fallbackSpeed}
  min={0.05}
  max={1}
  scale={100}
  digits={0}
  unit="%"
  hint="Speed of the return to centre / home after the subject is lost"
  onchange={(v) => studio.updateProfile((p) => (p.gimbal.fallbackSpeed = v))}
/>

<h4 class="field-label pt-2">Scene cuts</h4>
<Toggle
  label="Snap on scene cuts"
  hint="For edited videos and switchers: jump to the subject after a cut instead of panning"
  checked={cut.enabled}
  onchange={(v) => studio.updateProfile((p) => (p.sceneCut.enabled = v))}
/>
<Slider
  label="Cut sensitivity"
  value={cut.sensitivity}
  min={0}
  max={1}
  scale={100}
  digits={0}
  unit="%"
  disabled={!cut.enabled}
  onchange={(v) => studio.updateProfile((p) => (p.sceneCut.sensitivity = v))}
/>
<Slider
  label="Minimum time between cuts"
  value={cut.cooldownMs}
  min={100}
  max={3000}
  step={50}
  scale={0.001}
  digits={2}
  unit=" s"
  disabled={!cut.enabled}
  onchange={(v) => studio.updateProfile((p) => (p.sceneCut.cooldownMs = v))}
/>
