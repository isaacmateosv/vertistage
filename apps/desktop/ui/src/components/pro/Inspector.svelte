<script lang="ts">
  import Section from "../ui/Section.svelte";
  import BatchPanel from "./BatchPanel.svelte";
  import EnginePanel from "./EnginePanel.svelte";
  import EncodingPanel from "./EncodingPanel.svelte";
  import GimbalPanel from "./GimbalPanel.svelte";
  import OnlinePanel from "./OnlinePanel.svelte";
  import OutputsPanel from "./OutputsPanel.svelte";
  import ProfilePanel from "./ProfilePanel.svelte";
  import SubjectPanel from "./SubjectPanel.svelte";
</script>

<div class="flex items-center justify-between border-b border-studio-700 px-4 py-2.5">
  <span class="text-xs font-semibold tracking-widest text-studio-300 uppercase">Inspector</span>
</div>
<Section title="Gimbal physics" icon="move" open>
  <GimbalPanel />
</Section>
<Section title="AI engine" icon="gauge">
  <EnginePanel />
</Section>
<Section title="Subject lock & fallback" icon="user">
  <SubjectPanel />
</Section>
<Section title="Encoding" icon="sliders">
  <EncodingPanel />
</Section>
<Section title="Outputs" icon="broadcast">
  <OutputsPanel />
</Section>
<Section title="Online & network" icon="link">
  <OnlinePanel />
</Section>
<Section title="Batch engineering" icon="list">
  <BatchPanel />
</Section>
<Section title="Profile" icon="file">
  <ProfilePanel />
</Section>
