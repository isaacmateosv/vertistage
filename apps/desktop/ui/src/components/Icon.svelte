<script lang="ts" module>
  /** 24×24 stroke icons (drawn for VertiStage). */
  const PATHS = {
    alert: "M12 3 22 21H2Z M12 10v5 M12 18h.01",
    arrowDown: "M12 5v14 M6 13l6 6 6-6",
    arrowUp: "M12 19V5 M6 11l6-6 6 6",
    auto: "M12 3l1.8 5.2L19 10l-5.2 1.8L12 17l-1.8-5.2L5 10l5.2-1.8Z M19 16l.7 1.8L21.5 18.5l-1.8.7L19 21l-.7-1.8-1.8-.7 1.8-.7Z",
    broadcast:
      "M12 12h.01 M8.5 15.5a5 5 0 0 1 0-7 M15.5 8.5a5 5 0 0 1 0 7 M5.6 18.4a9 9 0 0 1 0-12.8 M18.4 5.6a9 9 0 0 1 0 12.8",
    camera: "M3 7h3.5l2-3h7l2 3H21v13H3Z M12 9a4 4 0 1 0 0 8a4 4 0 1 0 0-8",
    check: "M5 12.5l4.5 4.5L19 7",
    chevronDown: "M6 9l6 6 6-6",
    chevronUp: "M6 15l6-6 6 6",
    close: "M6 6l12 12 M18 6 6 18",
    crosshair: "M12 4a8 8 0 1 0 0 16a8 8 0 1 0 0-16 M12 1.5v5 M12 17.5v5 M1.5 12h5 M17.5 12h5",
    download: "M12 4v11 M7 10l5 5 5-5 M4 20h16",
    external: "M14 4h6v6 M20 4l-9 9 M18 14v6H4V6h6",
    file: "M4 4h16v16H4Z M8 4v16 M16 4v16 M4 8h4 M4 12h4 M4 16h4 M16 8h4 M16 12h4 M16 16h4",
    folder: "M3 6h6l2 2h10v11H3Z",
    gauge: "M12 14l4-4 M3.5 18a9 9 0 1 1 17 0",
    help: "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18 M9.5 9.5a2.5 2.5 0 1 1 3.5 2.3c-.6.3-1 .9-1 1.6v.6 M12 17h.01",
    home: "M3 11l9-8 9 8 M5 10v10h14V10 M10 20v-6h4v6",
    info: "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18 M12 11v6 M12 7h.01",
    link: "M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1 M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1",
    list: "M9 6h11 M9 12h11 M9 18h11 M4.5 6h.01 M4.5 12h.01 M4.5 18h.01",
    monitor: "M3 4h18v12H3Z M8 20h8 M12 16v4",
    move: "M12 3v18 M3 12h18 M9 6l3-3 3 3 M9 18l3 3 3-3 M6 9l-3 3 3 3 M18 9l3 3-3 3",
    pause: "M7 5h3v14H7Z M14 5h3v14h-3Z",
    pipette: "M14.5 3.5l6 6 M17.5 6.5l-10 10-3.5 1 1-3.5 10-10 M3 21l1.5-1.5",
    play: "M7 4.5l12.5 7.5L7 19.5Z",
    plus: "M12 5v14 M5 12h14",
    record: "M12 6a6 6 0 1 0 0 12a6 6 0 1 0 0-12",
    refresh: "M20 11a8 8 0 1 0-2.3 5.7 M20 4v7h-7",
    reset: "M4 4v6h6 M4.6 15a8 8 0 1 0 1.9-8.3L4 10",
    scissors:
      "M6 3a3 3 0 1 0 0 6a3 3 0 1 0 0-6 M6 15a3 3 0 1 0 0 6a3 3 0 1 0 0-6 M8.5 7.5 20 19 M8.5 16.5 20 5",
    sidebar: "M3 4h18v16H3Z M9 4v16",
    sliders: "M4 6h10 M18 6h2 M16 4v4 M4 12h4 M12 12h8 M10 10v4 M4 18h12 M20 18h0 M18 16v4",
    stop: "M6 6h12v12H6Z",
    trash: "M4 7h16 M9 7V4h6v3 M6 7l1 13h10l1-13",
    upload: "M12 20V9 M7 14l5-5 5 5 M4 4h16",
    user: "M12 4a4 4 0 1 0 0 8a4 4 0 1 0 0-8 M4 21a8 8 0 0 1 16 0",
  } as const;

  export type IconName = keyof typeof PATHS;
</script>

<script lang="ts">
  interface Props {
    name: IconName;
    size?: number;
    class?: string;
  }

  let { name, size = 16, class: className = "" }: Props = $props();
</script>

<svg
  width={size}
  height={size}
  viewBox="0 0 24 24"
  fill="none"
  stroke="currentColor"
  stroke-width="1.8"
  stroke-linecap="round"
  stroke-linejoin="round"
  aria-hidden="true"
  class="shrink-0 {className}"
>
  <path d={PATHS[name]} />
</svg>
