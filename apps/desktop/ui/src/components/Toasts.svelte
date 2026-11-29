<script lang="ts">
  import { studio } from "../lib/studio.svelte";
  import Icon from "./Icon.svelte";
</script>

<div
  class="pointer-events-none fixed right-4 bottom-12 z-50 flex w-80 flex-col gap-2"
  aria-live="polite"
>
  {#each studio.toasts as toast (toast.id)}
    <div
      class="pointer-events-auto flex gap-2.5 rounded-lg border bg-studio-800 p-3 shadow-xl shadow-black/40"
      class:border-zone-red={toast.kind === "error"}
      class:border-frame-green={toast.kind === "success"}
      class:border-studio-600={toast.kind === "info"}
      role={toast.kind === "error" ? "alert" : "status"}
    >
      <Icon
        name={toast.kind === "error" ? "alert" : toast.kind === "success" ? "check" : "info"}
        size={16}
        class={toast.kind === "error"
          ? "text-zone-red"
          : toast.kind === "success"
            ? "text-frame-green"
            : "text-led-blue"}
      />
      <div class="min-w-0 flex-1">
        <p class="text-sm font-medium">{toast.title}</p>
        {#if toast.body}<p class="mt-0.5 text-xs break-words text-studio-300">{toast.body}</p>{/if}
        {#if toast.action}
          {@const action = toast.action}
          <button
            type="button"
            class="mt-1.5 text-xs font-semibold text-led-blue hover:underline"
            onclick={() => {
              action.run();
              studio.dismissToast(toast.id);
            }}
          >
            {action.label}
          </button>
        {/if}
      </div>
      <button
        type="button"
        class="icon-btn self-start"
        aria-label="Dismiss"
        onclick={() => studio.dismissToast(toast.id)}
      >
        <Icon name="close" size={13} />
      </button>
    </div>
  {/each}
</div>
