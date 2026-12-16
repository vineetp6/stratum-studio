import type { ViewportState } from "./bindings";

export const MIN_ZOOM = 0.02;
export const MAX_ZOOM = 256;

/** Convention: screen = world * zoom + pan. */
export const clampZoom = (z: number): number =>
  Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, z));

export function panBy(v: ViewportState, dx: number, dy: number): ViewportState {
  return { ...v, pan_x: v.pan_x + dx, pan_y: v.pan_y + dy };
}

/** Zoom by `factor`, keeping the world point under (px, py) fixed on screen. */
export function zoomAt(
  v: ViewportState,
  px: number,
  py: number,
  factor: number,
): ViewportState {
  const zoom = clampZoom(v.zoom * factor);
  const ratio = zoom / v.zoom;
  return {
    zoom,
    pan_x: px - (px - v.pan_x) * ratio,
    pan_y: py - (py - v.pan_y) * ratio,
  };
}

export function screenToWorld(
  v: ViewportState,
  sx: number,
  sy: number,
): { x: number; y: number } {
  return { x: (sx - v.pan_x) / v.zoom, y: (sy - v.pan_y) / v.zoom };
}

/** Convert a wheel event delta to a zoom factor (smooth, exponential). */
export function wheelZoomFactor(deltaY: number): number {
  return Math.exp(-deltaY * 0.0015);
}

export const DEFAULT_VIEWPORT: ViewportState = { pan_x: 0, pan_y: 0, zoom: 1 };
