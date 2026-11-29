// Port of `vertistage_core::geometry::ViewportGeometry` so the editor draws exactly the Green
// viewport the engine will use. Keep in sync with `crates/vertistage-core/src/geometry.rs`.

import type { AspectRatio, NormPoint, NormRect, RectF, Size } from "./types";

/** Smallest Red Zone side, as a fraction of the canvas (`MIN_ZONE_FRACTION`). */
export const MIN_ZONE_FRACTION = 0.02;

export const FULL_ZONE: NormRect = { x: 0, y: 0, w: 1, h: 1 };

export const ASPECTS: { id: AspectRatio; label: string; hint: string }[] = [
  { id: "9:16", label: "9:16", hint: "TikTok, Reels, Shorts" },
  { id: "4:5", label: "4:5", hint: "Instagram feed" },
  { id: "3:4", label: "3:4", hint: "Portrait" },
  { id: "1:1", label: "1:1", hint: "Square" },
];

/** Width divided by height. */
export function aspectValue(aspect: AspectRatio): number {
  const [w, h] = aspect.split(":").map(Number);
  return (w ?? 9) / (h ?? 16);
}

/** Nearest even integer, never below 2. */
export function roundEven(value: number): number {
  if (!Number.isFinite(value) || value <= 2) return 2;
  return Math.max(2, Math.round(value / 2) * 2);
}

export function floorEven(value: number): number {
  return Math.max(0, Math.floor(value)) & ~1;
}

/** `NormRect::sanitized`: finite, at least `MIN_ZONE_FRACTION`, inside the canvas. */
export function sanitizeZone(zone: NormRect): NormRect {
  const { x, y, w, h } = zone;
  if (![x, y, w, h].every(Number.isFinite)) return { ...FULL_ZONE };
  const cw = Math.min(1, Math.max(MIN_ZONE_FRACTION, w));
  const ch = Math.min(1, Math.max(MIN_ZONE_FRACTION, h));
  return {
    x: Math.min(1 - cw, Math.max(0, x)),
    y: Math.min(1 - ch, Math.max(0, y)),
    w: cw,
    h: ch,
  };
}

export interface PixelRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** `NormRect::to_pixel_rect`: edges rounded to whole pixels, clamped inside the canvas. */
export function zoneToPixels(zone: NormRect, canvas: Size): PixelRect {
  const z = sanitizeZone(zone);
  const edge = (v: number, extent: number) => Math.min(extent, Math.max(0, Math.round(v * extent)));
  const x0 = edge(z.x, canvas.width);
  const y0 = edge(z.y, canvas.height);
  const x1 = Math.max(x0, edge(z.x + z.w, canvas.width));
  const y1 = Math.max(y0, edge(z.y + z.h, canvas.height));
  return { x: x0, y: y0, width: x1 - x0, height: y1 - y0 };
}

export interface ViewportGeometry {
  canvas: Size;
  red: PixelRect;
  crop: Size;
  railX: [number, number];
  railY: [number, number];
}

/** `ViewportGeometry::resolve`; `null` when the zone is too small for this canvas. */
export function resolveGeometry(
  canvas: Size,
  zone: NormRect,
  aspect: AspectRatio,
): ViewportGeometry | null {
  if (canvas.width < 2 || canvas.height < 2) return null;
  const red = zoneToPixels(zone, canvas);
  if (red.width < 2 || red.height < 2) return null;
  const ratio = aspectValue(aspect);
  const maxW = floorEven(red.width);
  const maxH = floorEven(red.height);
  let cropH = maxH;
  let cropW = roundEven(cropH * ratio);
  if (cropW > maxW) {
    cropW = maxW;
    cropH = Math.min(maxH, roundEven(cropW / ratio));
  }
  return {
    canvas,
    red,
    crop: { width: cropW, height: cropH },
    railX: [red.x, red.x + Math.max(0, red.width - cropW)],
    railY: [red.y, red.y + Math.max(0, red.height - cropH)],
  };
}

const clamp = (v: number, min: number, max: number) => Math.min(max, Math.max(min, v));

/** `viewport_centered_at`: the viewport nearest to centring `(cx, cy)` while on the rail. */
export function viewportCenteredAt(geometry: ViewportGeometry, cx: number, cy: number): RectF {
  const { crop, railX, railY } = geometry;
  return {
    x: clamp(cx - crop.width / 2, railX[0], railX[1]),
    y: clamp(cy - crop.height / 2, railY[0], railY[1]),
    w: crop.width,
    h: crop.height,
  };
}

/** The resting viewport before a subject is found: the home anchor, else the zone centre. */
export function restingViewport(geometry: ViewportGeometry, home: NormPoint | null): RectF {
  const { red, canvas } = geometry;
  if (home) {
    return viewportCenteredAt(geometry, home.x * canvas.width, home.y * canvas.height);
  }
  return viewportCenteredAt(geometry, red.x + red.width / 2, red.y + red.height / 2);
}

/** Output frame size for an output width (`AspectRatio::output_size`). */
export function outputSize(aspect: AspectRatio, width: number): Size {
  const w = Math.max(2, floorEven(width));
  return { width: w, height: roundEven(w / aspectValue(aspect)) };
}

export const OUTPUT_WIDTHS = [
  { width: 720, label: "720p" },
  { width: 1080, label: "1080p" },
  { width: 2160, label: "4K" },
];
